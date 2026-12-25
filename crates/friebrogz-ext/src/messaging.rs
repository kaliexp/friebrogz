//! Message routing for one extension: `runtime.sendMessage`, `tabs.sendMessage`, ports,
//! broadcast events and `scripting.executeScript` replies.
//!
//! Every context (the background, the popup, one content-script frame) owns an outbox of
//! deliveries. The browser hands a context its deliveries when it polls (see `rpc.rs`). The
//! router trusts nothing a page says about *who* it is: senders are built by the caller from
//! browser-side facts (tab, URL, frame), and `respond` only accepts an answer from a context
//! the request was actually delivered to.
//!
//! A delivery is a JSON object with a kind `k`:
//! `msg` (rid, msg, sender), `resp` (cid, ok+v | err), `conn` (pid, name, sender),
//! `port` (pid, msg, lid for the owner end), `disc` (pid, lid for the owner end),
//! `evt` (name, args).

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use url::Url;

pub const NO_RECEIVER: &str = "Could not establish connection. Receiving end does not exist.";
pub const PORT_CLOSED: &str = "The message port closed before a response was received.";
pub const DISCONNECTED_PORT: &str = "Attempting to use a disconnected port object";
pub const EXEC_TIMEOUT_MSG: &str = "Script execution timed out";

/// A context's undelivered output is capped; the oldest entries go first.
pub const MAX_OUTBOX: usize = 2000;
/// A request nobody answered in this time fails (Chrome's service worker limit is 5 minutes).
pub const PENDING_MAX_AGE: Duration = Duration::from_secs(300);
pub const EXEC_MAX_AGE: Duration = Duration::from_secs(20);
/// Closed documents remembered so that they cannot register again.
const MAX_DEAD: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ctx {
    Background,
    Popup,
    /// One document of a tab that runs the extension's content scripts. `key` is chosen by the
    /// page and only separates documents of the same tab.
    Frame { tab: u64, key: String },
}

/// Who sends, from browser-side facts only.
#[derive(Clone, Debug, PartialEq)]
pub struct Sender {
    pub ctx: Ctx,
    pub url: String,
    /// Chrome `Tab` object of the sending tab (content scripts only).
    pub tab: Option<Value>,
    pub frame_id: u32,
}

#[derive(Debug)]
struct CtxState {
    /// Event names the context has listeners for. `None` until it reports.
    events: Option<BTreeSet<String>>,
    frame_id: u32,
    outbox: VecDeque<Value>,
}

#[derive(Debug)]
struct Port {
    name: String,
    owner: Ctx,
    owner_lid: u64,
    receivers: Vec<Ctx>,
}

#[derive(Debug)]
struct Pending {
    from: Ctx,
    cid: u64,
    receivers: Vec<Ctx>,
    born: Instant,
}

#[derive(Debug)]
struct Exec {
    from: Ctx,
    cid: u64,
    born: Instant,
    /// `insertCSS`/`removeCSS`: resolves to `undefined` instead of injection results.
    css: bool,
}

/// What a receiver answered.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// No listener answered; the channel is closed.
    Closed,
    /// A response. `None` is `undefined`.
    Value(Option<Value>),
}

#[derive(Debug)]
pub struct Hub {
    ext_id: String,
    ctxs: HashMap<Ctx, CtxState>,
    /// The background's listener set, kept across stops. `None` until it has run once.
    bg_events: Option<BTreeSet<String>>,
    ports: HashMap<u64, Port>,
    pending: HashMap<u64, Pending>,
    execs: HashMap<u64, Exec>,
    frames_per_tab: HashMap<u64, u32>,
    /// Documents that were closed; they may not register again (a page that is being replaced
    /// can still send one last poll). Bounded.
    dead: HashSet<(u64, String)>,
    ready: HashSet<Ctx>,
    next_id: u64,
}

/// `scheme://host[:port]` of a URL, or an empty string.
pub fn origin_of(url: &str) -> String {
    let Ok(u) = Url::parse(url) else {
        return String::new();
    };
    let Some(host) = u.host_str() else {
        return String::new();
    };
    match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    }
}

impl Hub {
    pub fn new(ext_id: &str, bg_events: Option<BTreeSet<String>>) -> Hub {
        Hub {
            ext_id: ext_id.to_owned(),
            ctxs: HashMap::new(),
            bg_events,
            ports: HashMap::new(),
            pending: HashMap::new(),
            execs: HashMap::new(),
            frames_per_tab: HashMap::new(),
            dead: HashSet::new(),
            ready: HashSet::new(),
            next_id: 1,
        }
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // ----- contexts -----

    /// Makes a context known. Idempotent. Frames get their frame id here: 0 for the top frame,
    /// then 1, 2, ... per tab.
    pub fn register(&mut self, ctx: &Ctx, top: bool) {
        if self.ctxs.contains_key(ctx) {
            return;
        }
        let frame_id = match ctx {
            Ctx::Frame { tab, .. } if !top => {
                let n = self.frames_per_tab.entry(*tab).or_insert(0);
                *n += 1;
                *n
            }
            _ => 0,
        };
        self.ctxs.insert(ctx.clone(), CtxState { events: None, frame_id, outbox: VecDeque::new() });
    }

    pub fn is_registered(&self, ctx: &Ctx) -> bool {
        self.ctxs.contains_key(ctx)
    }

    /// The document was closed with its tab navigating, unloading or closing.
    pub fn is_dead(&self, ctx: &Ctx) -> bool {
        match ctx {
            Ctx::Frame { tab, key } => self.dead.contains(&(*tab, key.clone())),
            _ => false,
        }
    }

    pub fn frame_id(&self, ctx: &Ctx) -> u32 {
        self.ctxs.get(ctx).map_or(0, |c| c.frame_id)
    }

    pub fn set_events(&mut self, ctx: &Ctx, events: BTreeSet<String>) {
        if *ctx == Ctx::Background {
            self.bg_events = Some(events.clone());
        }
        if let Some(c) = self.ctxs.get_mut(ctx) {
            c.events = Some(events);
        }
    }

    pub fn bg_events(&self) -> Option<&BTreeSet<String>> {
        self.bg_events.as_ref()
    }

    pub fn set_bg_events(&mut self, events: Option<BTreeSet<String>>) {
        self.bg_events = events;
    }

    /// Whether `ctx` should receive `name`. A background that has never reported listens to
    /// everything (it has to run once to say what it needs).
    pub fn listens(&self, ctx: &Ctx, name: &str) -> bool {
        match ctx {
            Ctx::Background => self.bg_events.as_ref().is_none_or(|e| e.contains(name)),
            other => self
                .ctxs
                .get(other)
                .and_then(|c| c.events.as_ref())
                .is_some_and(|e| e.contains(name)),
        }
    }

    pub fn frames_of(&self, tab: u64, frame_id: Option<u32>) -> Vec<Ctx> {
        let mut out: Vec<(u32, Ctx)> = self
            .ctxs
            .iter()
            .filter_map(|(ctx, st)| match ctx {
                Ctx::Frame { tab: t, .. } if *t == tab && frame_id.is_none_or(|f| f == st.frame_id) => {
                    Some((st.frame_id, ctx.clone()))
                }
                _ => None,
            })
            .collect();
        out.sort_by_key(|(id, _)| *id);
        out.into_iter().map(|(_, c)| c).collect()
    }

    /// Every tab that has a registered content-script frame.
    pub fn tabs_with_frames(&self) -> BTreeSet<u64> {
        self.ctxs
            .keys()
            .filter_map(|c| match c {
                Ctx::Frame { tab, .. } => Some(*tab),
                _ => None,
            })
            .collect()
    }

    pub fn sender_json(&self, s: &Sender) -> Value {
        let mut v = json!({ "id": self.ext_id, "url": s.url, "frameId": s.frame_id });
        let origin = origin_of(&s.url);
        if !origin.is_empty() {
            v["origin"] = json!(origin);
        }
        if let Some(t) = &s.tab {
            v["tab"] = t.clone();
        }
        v
    }

    // ----- outboxes -----

    fn push(&mut self, ctx: &Ctx, delivery: Value) {
        if *ctx != Ctx::Background && !self.ctxs.contains_key(ctx) {
            return;
        }
        let st = self
            .ctxs
            .entry(ctx.clone())
            .or_insert_with(|| CtxState { events: None, frame_id: 0, outbox: VecDeque::new() });
        if st.outbox.len() >= MAX_OUTBOX {
            st.outbox.pop_front();
        }
        st.outbox.push_back(delivery);
        self.ready.insert(ctx.clone());
    }

    pub fn has_output(&self, ctx: &Ctx) -> bool {
        self.ctxs.get(ctx).is_some_and(|c| !c.outbox.is_empty())
    }

    pub fn drain(&mut self, ctx: &Ctx) -> Vec<Value> {
        self.ready.remove(ctx);
        self.ctxs
            .get_mut(ctx)
            .map(|c| c.outbox.drain(..).collect())
            .unwrap_or_default()
    }

    /// Contexts that got output since the last call.
    pub fn take_ready(&mut self) -> Vec<Ctx> {
        self.ready.drain().collect()
    }

    /// Drops the undelivered output of a context that is about to start fresh.
    pub fn clear_outbox(&mut self, ctx: &Ctx) {
        if let Some(c) = self.ctxs.get_mut(ctx) {
            c.outbox.clear();
        }
        self.ready.remove(ctx);
    }

    // ----- one-shot messages -----

    fn resolve(&mut self, to: &Ctx, cid: u64, result: Result<Option<Value>, String>) {
        let delivery = match result {
            Ok(Some(v)) => json!({ "k": "resp", "cid": cid, "ok": true, "v": v }),
            Ok(None) => json!({ "k": "resp", "cid": cid, "ok": true }),
            Err(e) => json!({ "k": "resp", "cid": cid, "err": e }),
        };
        self.push(to, delivery);
    }

    /// Delivers `message` to the listening contexts among `targets` (never the sender) and
    /// remembers where the answer goes. Returns the receivers, or `NO_RECEIVER`.
    pub fn send_message(
        &mut self,
        from: &Sender,
        cid: u64,
        message: Value,
        targets: &[Ctx],
        now: Instant,
    ) -> Result<Vec<Ctx>, String> {
        let receivers: Vec<Ctx> = targets
            .iter()
            .filter(|t| **t != from.ctx && self.listens(t, "runtime.onMessage"))
            .cloned()
            .collect();
        if receivers.is_empty() {
            return Err(NO_RECEIVER.into());
        }
        let rid = self.id();
        let sender = self.sender_json(from);
        for r in &receivers {
            self.push(r, json!({ "k": "msg", "rid": rid, "msg": message, "sender": sender }));
        }
        self.pending.insert(
            rid,
            Pending { from: from.ctx.clone(), cid, receivers: receivers.clone(), born: now },
        );
        Ok(receivers)
    }

    /// A receiver's answer. Ignored unless the request was delivered to `from`. The first value
    /// wins; the error comes only when every receiver closed without one.
    pub fn respond(&mut self, from: &Ctx, rid: u64, answer: Answer) {
        let Some(p) = self.pending.get_mut(&rid) else {
            return;
        };
        if !p.receivers.contains(from) {
            return;
        }
        match answer {
            Answer::Value(v) => {
                if let Some(p) = self.pending.remove(&rid) {
                    self.resolve(&p.from, p.cid, Ok(v));
                }
            }
            Answer::Closed => {
                p.receivers.retain(|r| r != from);
                if p.receivers.is_empty()
                    && let Some(p) = self.pending.remove(&rid)
                {
                    self.resolve(&p.from, p.cid, Err(PORT_CLOSED.into()));
                }
            }
        }
    }

    /// Requests that `ctx` still has to answer, plus the ones it is waiting on.
    pub fn pending_for(&self, ctx: &Ctx) -> usize {
        self.pending
            .values()
            .filter(|p| p.from == *ctx || p.receivers.contains(ctx))
            .count()
            + self.execs.values().filter(|e| e.from == *ctx).count()
    }

    // ----- ports -----

    /// Opens a port from `from` to the contexts among `targets` that listen for `onConnect`.
    /// `lid` is the sender's local handle, echoed on deliveries to its end.
    pub fn connect(
        &mut self,
        from: &Sender,
        lid: u64,
        name: &str,
        targets: &[Ctx],
    ) -> Result<(u64, Vec<Ctx>), String> {
        let receivers: Vec<Ctx> = targets
            .iter()
            .filter(|t| **t != from.ctx && self.listens(t, "runtime.onConnect"))
            .cloned()
            .collect();
        if receivers.is_empty() {
            return Err(NO_RECEIVER.into());
        }
        let pid = self.id();
        let sender = self.sender_json(from);
        for r in &receivers {
            self.push(r, json!({ "k": "conn", "pid": pid, "name": name, "sender": sender }));
        }
        self.ports.insert(
            pid,
            Port { name: name.to_owned(), owner: from.ctx.clone(), owner_lid: lid, receivers: receivers.clone() },
        );
        Ok((pid, receivers))
    }

    pub fn port_name(&self, pid: u64) -> Option<&str> {
        self.ports.get(&pid).map(|p| p.name.as_str())
    }

    pub fn port_post(&mut self, from: &Ctx, pid: u64, msg: Value) -> Result<(), String> {
        let Some(port) = self.ports.get(&pid) else {
            return Err(DISCONNECTED_PORT.into());
        };
        if port.owner == *from {
            for r in port.receivers.clone() {
                self.push(&r, json!({ "k": "port", "pid": pid, "msg": msg }));
            }
            Ok(())
        } else if port.receivers.contains(from) {
            let (owner, lid) = (port.owner.clone(), port.owner_lid);
            self.push(&owner, json!({ "k": "port", "pid": pid, "lid": lid, "msg": msg }));
            Ok(())
        } else {
            Err(DISCONNECTED_PORT.into())
        }
    }

    /// Closes `from`'s end. The owner closing ends the port for everyone; the last receiver
    /// closing ends it for the owner.
    pub fn port_disconnect(&mut self, from: &Ctx, pid: u64) {
        let Some(port) = self.ports.get_mut(&pid) else {
            return;
        };
        if port.owner == *from {
            if let Some(port) = self.ports.remove(&pid) {
                for r in port.receivers {
                    self.push(&r, json!({ "k": "disc", "pid": pid }));
                }
            }
        } else if port.receivers.contains(from) {
            port.receivers.retain(|r| r != from);
            if port.receivers.is_empty()
                && let Some(port) = self.ports.remove(&pid)
            {
                self.push(&port.owner, json!({ "k": "disc", "pid": pid, "lid": port.owner_lid }));
            }
        }
    }

    /// Ports with the background at either end.
    pub fn bg_ports(&self) -> usize {
        self.ports
            .values()
            .filter(|p| p.owner == Ctx::Background || p.receivers.contains(&Ctx::Background))
            .count()
    }

    // ----- broadcasts -----

    /// Delivers an event to every context that listens for it (except `exclude`). Returns the
    /// receivers, so the host can wake a stopped background.
    pub fn broadcast(&mut self, name: &str, args: Value, exclude: Option<&Ctx>) -> Vec<Ctx> {
        let mut targets: Vec<Ctx> = self
            .ctxs
            .keys()
            .filter(|c| **c != Ctx::Background)
            .cloned()
            .collect();
        targets.push(Ctx::Background);
        targets.retain(|c| Some(c) != exclude && self.listens(c, name));
        for t in &targets {
            self.push(t, json!({ "k": "evt", "name": name, "args": args }));
        }
        targets
    }

    /// Delivers an event to the background alone.
    pub fn to_background(&mut self, name: &str, args: Value) -> bool {
        if !self.listens(&Ctx::Background, name) {
            return false;
        }
        self.push(&Ctx::Background, json!({ "k": "evt", "name": name, "args": args }));
        true
    }

    /// Queues an event for the background whether or not it said it listens (for
    /// `onInstalled`: a new version has to run once to register its listeners).
    pub fn queue_background(&mut self, name: &str, args: Value) {
        self.push(&Ctx::Background, json!({ "k": "evt", "name": name, "args": args }));
    }

    /// Closes every context (the extension was disabled or replaced).
    pub fn close_all(&mut self) {
        let all: Vec<Ctx> = self.ctxs.keys().cloned().collect();
        for ctx in all {
            self.ctx_closed(&ctx);
        }
        self.ready.clear();
        self.pending.clear();
        self.execs.clear();
        self.ports.clear();
    }

    // ----- script execution -----

    pub fn begin_exec(&mut self, from: &Ctx, cid: u64, now: Instant, css: bool) -> u64 {
        let eid = self.id();
        self.execs.insert(eid, Exec { from: from.clone(), cid, born: now, css });
        eid
    }

    /// The injected script reported back. `Ok(None)` is an `undefined` result.
    pub fn finish_exec(&mut self, eid: u64, result: Result<Option<Value>, String>) -> bool {
        let Some(e) = self.execs.remove(&eid) else {
            return false;
        };
        let css = e.css;
        let mapped = result.map(|r| {
            if css {
                return None;
            }
            let mut item = json!({ "frameId": 0, "documentId": "" });
            if let Some(v) = r {
                item["result"] = v;
            }
            Some(Value::Array(vec![item]))
        });
        self.resolve(&e.from, e.cid, mapped);
        true
    }

    // ----- teardown -----

    /// A context is gone: its ports close, answers it owed fail, requests it made are dropped.
    pub fn ctx_closed(&mut self, ctx: &Ctx) {
        self.ctxs.remove(ctx);
        self.ready.remove(ctx);
        let pids: Vec<u64> = self
            .ports
            .iter()
            .filter(|(_, p)| p.owner == *ctx || p.receivers.contains(ctx))
            .map(|(pid, _)| *pid)
            .collect();
        for pid in pids {
            self.port_disconnect(ctx, pid);
        }
        self.pending.retain(|_, p| p.from != *ctx);
        self.execs.retain(|_, e| e.from != *ctx);
        let owed: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.receivers.contains(ctx))
            .map(|(rid, _)| *rid)
            .collect();
        for rid in owed {
            self.respond(ctx, rid, Answer::Closed);
        }
    }

    /// Every content-script frame of a tab is gone (navigation, close, unload).
    pub fn tab_gone(&mut self, tab: u64) {
        for ctx in self.frames_of(tab, None) {
            if let Ctx::Frame { tab, key } = &ctx {
                if self.dead.len() >= MAX_DEAD {
                    self.dead.clear();
                }
                self.dead.insert((*tab, key.clone()));
            }
            self.ctx_closed(&ctx);
        }
        self.frames_per_tab.remove(&tab);
    }

    /// Fails requests and scripts that nobody answered in time. Returns true if any failed.
    pub fn sweep(&mut self, now: Instant) -> bool {
        let old: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| now.duration_since(p.born) >= PENDING_MAX_AGE)
            .map(|(rid, _)| *rid)
            .collect();
        let slow: Vec<u64> = self
            .execs
            .iter()
            .filter(|(_, e)| now.duration_since(e.born) >= EXEC_MAX_AGE)
            .map(|(eid, _)| *eid)
            .collect();
        let any = !old.is_empty() || !slow.is_empty();
        for rid in old {
            if let Some(p) = self.pending.remove(&rid) {
                self.resolve(&p.from, p.cid, Err(PORT_CLOSED.into()));
            }
        }
        for eid in slow {
            self.finish_exec(eid, Err(EXEC_TIMEOUT_MSG.into()));
        }
        any
    }

    /// When `sweep` has work next.
    pub fn next_sweep(&self) -> Option<Instant> {
        let p = self.pending.values().map(|p| p.born + PENDING_MAX_AGE);
        let e = self.execs.values().map(|e| e.born + EXEC_MAX_AGE);
        p.chain(e).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(tab: u64, key: &str) -> Ctx {
        Ctx::Frame { tab, key: key.into() }
    }

    fn events(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    fn sender(ctx: &Ctx, url: &str) -> Sender {
        Sender { ctx: ctx.clone(), url: url.into(), tab: None, frame_id: 0 }
    }

    /// A hub with a background that listens for messages and ports, and one top frame.
    fn hub() -> (Hub, Ctx) {
        let mut h = Hub::new("extid", Some(events(&["runtime.onMessage", "runtime.onConnect"])));
        let f = frame(7, "doc");
        h.register(&f, true);
        h.set_events(&f, events(&["runtime.onMessage", "runtime.onConnect", "storage.onChanged"]));
        (h, f)
    }

    #[test]
    fn content_to_background_round_trip_with_a_value() {
        let (mut h, f) = hub();
        let now = Instant::now();
        let mut s = sender(&f, "https://example.com/page");
        s.tab = Some(json!({"id": 7, "url": "https://example.com/page"}));
        let to = h.send_message(&s, 11, json!({"hello": 1}), &[Ctx::Background], now).unwrap();
        assert_eq!(to, vec![Ctx::Background]);
        assert_eq!(h.take_ready(), vec![Ctx::Background]);

        let got = h.drain(&Ctx::Background);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["k"], "msg");
        assert_eq!(got[0]["msg"], json!({"hello": 1}));
        assert_eq!(got[0]["sender"]["tab"]["id"], 7);
        assert_eq!(got[0]["sender"]["url"], "https://example.com/page");
        assert_eq!(got[0]["sender"]["origin"], "https://example.com");
        assert_eq!(got[0]["sender"]["id"], "extid");
        let rid = got[0]["rid"].as_u64().unwrap();
        assert_eq!(h.pending_for(&Ctx::Background), 1);

        h.respond(&Ctx::Background, rid, Answer::Value(Some(json!("pong"))));
        let back = h.drain(&f);
        assert_eq!(back, vec![json!({"k": "resp", "cid": 11, "ok": true, "v": "pong"})]);
        assert_eq!(h.pending_for(&Ctx::Background), 0);
    }

    #[test]
    fn an_undefined_response_has_no_value_key() {
        let (mut h, f) = hub();
        h.send_message(&sender(&f, "https://a.test/"), 1, json!(null), &[Ctx::Background], Instant::now()).unwrap();
        let rid = h.drain(&Ctx::Background)[0]["rid"].as_u64().unwrap();
        h.respond(&Ctx::Background, rid, Answer::Value(None));
        assert_eq!(h.drain(&f), vec![json!({"k": "resp", "cid": 1, "ok": true})]);
    }

    #[test]
    fn no_listening_receiver_fails_with_chromes_error() {
        let (mut h, f) = hub();
        let now = Instant::now();
        // The sender is never its own receiver.
        assert_eq!(
            h.send_message(&sender(&f, "https://a.test/"), 1, json!(1), std::slice::from_ref(&f), now).unwrap_err(),
            NO_RECEIVER
        );
        // A context that has not registered an onMessage listener is not a receiver.
        let other = frame(8, "x");
        h.register(&other, true);
        h.set_events(&other, events(&["storage.onChanged"]));
        assert_eq!(
            h.send_message(&sender(&Ctx::Background, "chrome-extension://extid/bg"), 2, json!(1), &[other, Ctx::Popup], now)
                .unwrap_err(),
            NO_RECEIVER
        );
        assert!(h.take_ready().is_empty());
    }

    #[test]
    fn a_background_that_never_ran_is_assumed_to_listen_and_a_known_one_is_trusted() {
        let mut h = Hub::new("e", None);
        let f = frame(1, "d");
        h.register(&f, true);
        assert!(h.send_message(&sender(&f, "https://a.test/"), 1, json!(1), &[Ctx::Background], Instant::now()).is_ok());
        h.set_bg_events(Some(events(&["alarms.onAlarm"])));
        assert_eq!(
            h.send_message(&sender(&f, "https://a.test/"), 2, json!(1), &[Ctx::Background], Instant::now()).unwrap_err(),
            NO_RECEIVER
        );
    }

    #[test]
    fn first_answer_wins_and_the_error_needs_every_receiver_to_close() {
        let (mut h, f) = hub();
        h.register(&Ctx::Popup, true);
        h.set_events(&Ctx::Popup, events(&["runtime.onMessage"]));
        let s = sender(&f, "https://a.test/");
        let to = h.send_message(&s, 5, json!("q"), &[Ctx::Background, Ctx::Popup], Instant::now()).unwrap();
        assert_eq!(to.len(), 2);
        let rid = h.drain(&Ctx::Popup)[0]["rid"].as_u64().unwrap();
        h.drain(&Ctx::Background);

        h.respond(&Ctx::Popup, rid, Answer::Closed);
        assert!(h.drain(&f).is_empty(), "one receiver still may answer");
        h.respond(&Ctx::Background, rid, Answer::Value(Some(json!(2))));
        assert_eq!(h.drain(&f)[0]["v"], 2);
        h.respond(&Ctx::Popup, rid, Answer::Value(Some(json!(3))));
        assert!(h.drain(&f).is_empty(), "late answers are dropped");

        let to = h.send_message(&s, 6, json!("q"), &[Ctx::Background, Ctx::Popup], Instant::now()).unwrap();
        assert_eq!(to.len(), 2);
        let rid = h.drain(&Ctx::Popup)[0]["rid"].as_u64().unwrap();
        h.respond(&Ctx::Popup, rid, Answer::Closed);
        h.respond(&Ctx::Background, rid, Answer::Closed);
        assert_eq!(h.drain(&f), vec![json!({"k": "resp", "cid": 6, "err": PORT_CLOSED})]);
    }

    #[test]
    fn an_answer_from_a_context_that_did_not_receive_the_request_is_ignored() {
        let (mut h, f) = hub();
        let evil = frame(9, "evil");
        h.register(&evil, true);
        h.send_message(&sender(&f, "https://a.test/"), 1, json!(1), &[Ctx::Background], Instant::now()).unwrap();
        let rid = h.drain(&Ctx::Background)[0]["rid"].as_u64().unwrap();
        h.respond(&evil, rid, Answer::Value(Some(json!("forged"))));
        assert!(h.drain(&f).is_empty());
        assert_eq!(h.pending_for(&Ctx::Background), 1, "still waiting for the real receiver");
    }

    #[test]
    fn a_closing_receiver_fails_its_requests_and_a_closing_sender_drops_them() {
        let (mut h, f) = hub();
        let now = Instant::now();
        h.send_message(&sender(&f, "https://a.test/"), 1, json!(1), &[Ctx::Background], now).unwrap();
        h.drain(&Ctx::Background);
        h.ctx_closed(&Ctx::Background);
        assert_eq!(h.drain(&f), vec![json!({"k": "resp", "cid": 1, "err": PORT_CLOSED})]);

        h.send_message(&sender(&f, "https://a.test/"), 2, json!(1), &[Ctx::Background], now).unwrap();
        let rid = h.drain(&Ctx::Background)[0]["rid"].as_u64().unwrap();
        h.ctx_closed(&f);
        h.respond(&Ctx::Background, rid, Answer::Value(Some(json!(1))));
        assert_eq!(h.pending_for(&Ctx::Background), 0);
        assert!(!h.is_registered(&f));
    }

    #[test]
    fn unanswered_requests_expire() {
        let (mut h, f) = hub();
        let t0 = Instant::now();
        h.send_message(&sender(&f, "https://a.test/"), 1, json!(1), &[Ctx::Background], t0).unwrap();
        assert_eq!(h.next_sweep(), Some(t0 + PENDING_MAX_AGE));
        assert!(!h.sweep(t0 + Duration::from_secs(299)));
        assert!(h.sweep(t0 + PENDING_MAX_AGE));
        assert_eq!(h.drain(&f)[0]["err"], PORT_CLOSED);
        assert_eq!(h.next_sweep(), None);
    }

    #[test]
    fn ports_carry_messages_both_ways_and_disconnect_from_either_side() {
        let (mut h, f) = hub();
        let (pid, to) = h.connect(&sender(&f, "https://a.test/"), 3, "chan", &[Ctx::Background]).unwrap();
        assert_eq!(to, vec![Ctx::Background]);
        assert_eq!(h.port_name(pid), Some("chan"));
        let conn = h.drain(&Ctx::Background);
        assert_eq!(conn[0]["k"], "conn");
        assert_eq!(conn[0]["name"], "chan");
        assert_eq!(conn[0]["pid"], pid);
        assert_eq!(h.bg_ports(), 1);

        h.port_post(&f, pid, json!({"from": "content"})).unwrap();
        assert_eq!(h.drain(&Ctx::Background), vec![json!({"k": "port", "pid": pid, "msg": {"from": "content"}})]);
        h.port_post(&Ctx::Background, pid, json!({"from": "bg"})).unwrap();
        assert_eq!(h.drain(&f), vec![json!({"k": "port", "pid": pid, "lid": 3, "msg": {"from": "bg"}})]);

        h.port_disconnect(&Ctx::Background, pid);
        assert_eq!(h.drain(&f), vec![json!({"k": "disc", "pid": pid, "lid": 3})]);
        assert_eq!(h.port_post(&f, pid, json!(1)).unwrap_err(), DISCONNECTED_PORT);
        assert_eq!(h.bg_ports(), 0);

        let (pid, _) = h.connect(&sender(&f, "https://a.test/"), 4, "again", &[Ctx::Background]).unwrap();
        h.drain(&Ctx::Background);
        h.port_disconnect(&f, pid);
        assert_eq!(h.drain(&Ctx::Background), vec![json!({"k": "disc", "pid": pid})]);
    }

    #[test]
    fn a_port_to_nobody_fails_and_a_stranger_cannot_use_a_port() {
        let (mut h, f) = hub();
        assert_eq!(
            h.connect(&sender(&f, "https://a.test/"), 1, "x", &[Ctx::Popup]).unwrap_err(),
            NO_RECEIVER
        );
        let (pid, _) = h.connect(&sender(&f, "https://a.test/"), 1, "x", &[Ctx::Background]).unwrap();
        let stranger = frame(2, "s");
        h.register(&stranger, true);
        assert_eq!(h.port_post(&stranger, pid, json!(1)).unwrap_err(), DISCONNECTED_PORT);
        h.port_disconnect(&stranger, pid);
        assert_eq!(h.bg_ports(), 1, "a stranger cannot close it either");
    }

    #[test]
    fn closing_a_context_disconnects_its_ports() {
        let (mut h, f) = hub();
        let (pid, _) = h.connect(&sender(&f, "https://a.test/"), 9, "x", &[Ctx::Background]).unwrap();
        h.drain(&Ctx::Background);
        h.ctx_closed(&f);
        assert_eq!(h.drain(&Ctx::Background), vec![json!({"k": "disc", "pid": pid})]);
        assert_eq!(h.bg_ports(), 0);

        let (mut h, f) = hub();
        let (pid, _) = h.connect(&sender(&f, "https://a.test/"), 9, "x", &[Ctx::Background]).unwrap();
        h.ctx_closed(&Ctx::Background);
        assert_eq!(h.drain(&f), vec![json!({"k": "disc", "pid": pid, "lid": 9})]);
    }

    #[test]
    fn frames_get_ids_per_tab_and_are_addressable() {
        let mut h = Hub::new("e", None);
        let (top, a, b, other) = (frame(1, "t"), frame(1, "a"), frame(1, "b"), frame(2, "t"));
        h.register(&a, false);
        h.register(&top, true);
        h.register(&b, false);
        h.register(&other, true);
        h.register(&a, false);
        assert_eq!((h.frame_id(&top), h.frame_id(&a), h.frame_id(&b), h.frame_id(&other)), (0, 1, 2, 0));
        assert_eq!(h.frames_of(1, None), vec![top.clone(), a.clone(), b.clone()]);
        assert_eq!(h.frames_of(1, Some(2)), vec![b]);
        assert_eq!(h.frames_of(3, None), Vec::<Ctx>::new());
        assert_eq!(h.tabs_with_frames(), BTreeSet::from([1, 2]));
        h.tab_gone(1);
        assert!(h.frames_of(1, None).is_empty());
        assert_eq!(h.tabs_with_frames(), BTreeSet::from([2]));
        let again = frame(1, "n");
        h.register(&again, false);
        assert_eq!(h.frame_id(&again), 1, "frame numbering restarts with the next document");
    }

    #[test]
    fn broadcast_reaches_only_listeners_and_skips_the_origin() {
        let (mut h, f) = hub();
        let quiet = frame(3, "q");
        h.register(&quiet, true);
        h.set_events(&quiet, events(&["runtime.onMessage"]));
        h.set_bg_events(Some(events(&["storage.onChanged"])));
        let to = h.broadcast("storage.onChanged", json!([{"k": {"newValue": 1}}, "local"]), Some(&Ctx::Popup));
        assert_eq!(to.len(), 2);
        assert!(to.contains(&f) && to.contains(&Ctx::Background));
        assert_eq!(h.drain(&f)[0]["name"], "storage.onChanged");
        assert!(h.drain(&quiet).is_empty());
        assert!(h.drain(&Ctx::Background).len() == 1);

        let to = h.broadcast("storage.onChanged", json!([]), Some(&f));
        assert_eq!(to, vec![Ctx::Background]);
        assert!(!h.to_background("tabs.onCreated", json!([])));
        assert!(h.to_background("storage.onChanged", json!([])));
    }

    #[test]
    fn the_outbox_is_bounded_and_drops_the_oldest() {
        let (mut h, _) = hub();
        for i in 0..MAX_OUTBOX + 5 {
            h.to_background("runtime.onMessage", json!([i]));
        }
        let got = h.drain(&Ctx::Background);
        assert_eq!(got.len(), MAX_OUTBOX);
        assert_eq!(got[0]["args"], json!([5]));
        assert!(h.drain(&Ctx::Background).is_empty());
    }

    #[test]
    fn deliveries_to_unknown_frames_are_dropped() {
        let (mut h, f) = hub();
        let gone = frame(99, "gone");
        h.push(&gone, json!({"k": "evt"}));
        assert!(h.take_ready().is_empty());
        assert!(!h.is_registered(&gone));
        h.push(&f, json!({"k": "evt"}));
        assert_eq!(h.take_ready(), vec![f.clone()]);
        h.push(&f, json!({"k": "evt"}));
        h.clear_outbox(&f);
        assert!(h.drain(&f).is_empty());
    }

    #[test]
    fn script_results_come_back_as_injection_results() {
        let (mut h, _) = hub();
        let now = Instant::now();
        let eid = h.begin_exec(&Ctx::Background, 4, now, false);
        assert_eq!(h.pending_for(&Ctx::Background), 1);
        assert!(h.finish_exec(eid, Ok(Some(json!(42)))));
        assert!(!h.finish_exec(eid, Ok(None)), "a result counts once");
        assert_eq!(
            h.drain(&Ctx::Background),
            vec![json!({"k": "resp", "cid": 4, "ok": true, "v": [{"frameId": 0, "documentId": "", "result": 42}]})]
        );
        let eid = h.begin_exec(&Ctx::Background, 5, now, false);
        h.finish_exec(eid, Err("boom".into()));
        assert_eq!(h.drain(&Ctx::Background), vec![json!({"k": "resp", "cid": 5, "err": "boom"})]);
        let eid = h.begin_exec(&Ctx::Background, 6, now, false);
        assert!(h.sweep(now + EXEC_MAX_AGE));
        assert_eq!(h.drain(&Ctx::Background)[0]["err"], EXEC_TIMEOUT_MSG);
        assert!(!h.finish_exec(eid, Ok(None)));
    }

    #[test]
    fn sender_origin_handles_extension_and_odd_urls() {
        assert_eq!(origin_of("https://a.test:8443/x?y"), "https://a.test:8443");
        assert_eq!(origin_of("chrome-extension://abc/popup.html"), "chrome-extension://abc");
        assert_eq!(origin_of("about:blank"), "");
        assert_eq!(origin_of("garbage"), "");
    }
}
