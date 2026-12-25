//! Background contexts, messaging, alarms and tab events as the manager drives them.
//!
//! The host (the app) owns the WebViews. It asks `background_commands` what to start or stop,
//! hands bridge calls to `handle_rpc`, and moves deliveries to the pages that poll for them
//! (`take_ready`, `drain`). Everything here is deterministic given the clock the host passes in.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use url::Url;

use crate::alarms::{Alarms, MIN_PACKED_MS, MIN_UNPACKED_MS};
use crate::background;
use crate::lifecycle::{Command, Lifecycle, Phase};
use crate::messaging::{Answer, Ctx, Hub, NO_RECEIVER, Sender};
use crate::tabinfo::{self, TabEntry};
use crate::{Caller, Effect, ExtData, Extension, ExtensionManager, RpcContext, manifest, util};

/// Stands where the one-shot reporting URL goes in `Effect::EvalInTab` scripts.
pub const EXEC_URL_PLACEHOLDER: &str = "__FRIEBROGZ_EXEC_URL__";

/// Wall-clock milliseconds since the Unix epoch.
pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// What the host must do with a background WebView.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BgCommand {
    Start { ext_id: String, url: Url },
    Stop { ext_id: String },
}

/// Per-extension background state: lifecycle, router, alarms and what is saved across runs.
pub(crate) struct BgData {
    pub(crate) life: Lifecycle,
    pub(crate) hub: Hub,
    pub(crate) alarms: Alarms,
    path: PathBuf,
    version: String,
    /// `onInstalled` to deliver on the next start: reason and previous version.
    pub(crate) installed: Option<(&'static str, Option<String>)>,
    pub(crate) has_background: bool,
    dirty: bool,
}

impl BgData {
    pub(crate) fn load(id: &str, raw: &Value, unpacked: bool, storage_dir: &Path) -> BgData {
        let path = storage_dir.join(format!("{id}.bg.json"));
        let saved: Option<Value> = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let version = manifest::str_field(raw, "version");
        let bg = background::parse(raw);
        let installed = bg.as_ref().and_then(|_| {
            match saved.as_ref().and_then(|s| s.get("version")).and_then(Value::as_str) {
                None => Some(("install", None)),
                Some(prev) if prev != version => Some(("update", Some(prev.to_owned()))),
                Some(_) => None,
            }
        });
        let events = saved
            .as_ref()
            .and_then(|s| s.get("events"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
            });
        let min = if unpacked { MIN_UNPACKED_MS } else { MIN_PACKED_MS };
        let alarms = Alarms::load(
            min,
            saved.as_ref().and_then(|s| s.get("alarms")).unwrap_or(&Value::Null),
        );
        BgData {
            life: Lifecycle::new(bg.as_ref().is_some_and(|b| b.persistent), Instant::now()),
            hub: Hub::new(id, events),
            alarms,
            path,
            version,
            installed,
            has_background: bg.is_some(),
            dirty: false,
        }
    }

    fn write(&self) -> io::Result<()> {
        let events = self.hub.bg_events().map(|e| e.iter().collect::<Vec<_>>());
        let v = json!({ "version": self.version, "events": events, "alarms": self.alarms.to_json() });
        util::write_atomic(&self.path, &serde_json::to_vec(&v).map_err(io::Error::other)?)
    }

    pub(crate) fn save_if_dirty(&mut self) {
        if self.dirty || self.alarms.take_dirty() {
            match self.write() {
                Ok(()) => self.dirty = false,
                Err(e) => log::warn!("saving {}: {e}", self.path.display()),
            }
        }
    }

    pub(crate) fn remove_files(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn bg_url_string(ext: &Extension) -> Option<String> {
    let bg = ext.background.as_ref()?;
    Some(format!("chrome-extension://{}{}", ext.id, background::url_path(bg.page_path())))
}

fn popup_url_string(ext: &Extension) -> String {
    let p = ext.popup.as_deref().unwrap_or("");
    format!("chrome-extension://{}{}", ext.id, background::url_path(p))
}

/// Splits the page-supplied context key (`t<key>` for a top frame, `s<key>` otherwise).
fn parse_ctx_key(raw: &str) -> Option<(bool, String)> {
    let mut chars = raw.chars();
    let top = match chars.next()? {
        't' => true,
        's' => false,
        _ => return None,
    };
    let key: String = chars.collect();
    (!key.is_empty() && key.len() <= 48 && key.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some((top, key))
}

/// The context a bridge call comes from. The tab is the browser's; only the document key is
/// the page's, and it only separates documents of the same tab.
pub fn caller_ctx(ctx: &RpcContext) -> Result<(Ctx, bool), String> {
    match ctx.caller {
        Caller::Background => Ok((Ctx::Background, true)),
        Caller::Popup => Ok((Ctx::Popup, true)),
        Caller::Unknown if ctx.tab.is_none() => Ok((Ctx::Background, true)),
        Caller::Content | Caller::Unknown => {
            let tab = ctx.tab.as_ref().ok_or("No tab")?.id;
            let (top, key) = parse_ctx_key(&ctx.ctx_key).ok_or("bad request")?;
            Ok((Ctx::Frame { tab, key }, top))
        }
    }
}

/// What a content script may call. Everything else needs an extension page.
fn content_may_call(method: &str) -> bool {
    matches!(
        method,
        "runtime.getManifest"
            | "runtime.poll"
            | "runtime.listeners"
            | "runtime.sendMessage"
            | "runtime.respond"
            | "runtime.connect"
            | "runtime.contextClosed"
            | "port.post"
            | "port.disconnect"
    ) || method.starts_with("storage.")
}

pub(crate) fn allowed(caller: Caller, method: &str) -> bool {
    caller != Caller::Content || content_may_call(method)
}

fn bad(what: &str) -> String {
    format!("Invalid {what}")
}

fn u64_param(params: &Value, key: &str) -> Result<u64, String> {
    params.get(key).and_then(Value::as_u64).ok_or_else(|| bad(key))
}

fn tab_json(tabs: &[TabEntry], id: u64) -> Option<Value> {
    tabs.iter().position(|t| t.id == id).map(|i| tabs[i].to_json(i))
}

/// Wraps `body` (statements that `return` a value) so its result, or the error it throws, is
/// reported to the one-shot URL. Promises are awaited.
fn exec_wrapper(body: &str) -> String {
    format!(
        "(function () {{\n\
         var U = \"{EXEC_URL_PLACEHOLDER}\", done = false;\n\
         function b64(s) {{ return btoa(unescape(encodeURIComponent(s))).replace(/\\+/g, '-').replace(/\\//g, '_').replace(/=+$/, ''); }}\n\
         function send(o) {{ if (done) {{ return; }} done = true; var s;\n\
           try {{ s = JSON.stringify(o); }} catch (e) {{ s = JSON.stringify({{ err: 'Result is not serializable' }}); }}\n\
           try {{ fetch(U + '&p=' + b64(s)); }} catch (e) {{}} }}\n\
         function msg(e) {{ return String(e && e.message !== undefined ? e.message : e); }}\n\
         try {{\n\
           var r = (function () {{\n{body}\n}})();\n\
           Promise.resolve(r).then(function (v) {{ send(v === undefined ? {{ u: true }} : {{ ok: v }}); }}, function (e) {{ send({{ err: msg(e) }}); }});\n\
         }} catch (e) {{ send({{ err: msg(e) }}); }}\n\
         }})();\n"
    )
}

fn read_ext_files(dir: &Path, files: &[String]) -> Result<Vec<String>, String> {
    files
        .iter()
        .map(|f| {
            util::resolve_in(dir, f.trim_start_matches('/'))
                .and_then(|p| fs::read_to_string(p).ok())
                .map(|t| t.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(t))
                .ok_or_else(|| format!("Could not load file: '{f}'."))
        })
        .collect()
}

fn target_tab(params: &Value, tabs: &[TabEntry]) -> Result<u64, String> {
    let target = params.get("target").ok_or_else(|| bad("target"))?;
    let tab = target.get("tabId").and_then(Value::as_u64).ok_or_else(|| bad("target.tabId"))?;
    let entry = tabs.iter().find(|t| t.id == tab).ok_or_else(|| format!("No tab with id: {tab}."))?;
    if !entry.loaded {
        return Err(format!("No tab with id: {tab}."));
    }
    if let Some(ids) = target.get("frameIds").and_then(Value::as_array)
        && ids.iter().any(|f| f.as_u64() != Some(0))
    {
        return Err("Not supported in Friebrogz: only the top frame (frameId 0) can be targeted".into());
    }
    Ok(tab)
}

fn string_array(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

impl ExtensionManager {
    // ----- install, enable, uninstall -----

    /// A background that was running when its extension is replaced or removed must stop.
    pub(crate) fn retire_background(&mut self, id: &str, old: &mut ExtData) {
        if old.bg.life.phase() != Phase::Stopped {
            self.commands.push(BgCommand::Stop { ext_id: id.to_owned() });
        }
        old.bg.life.stopped(Instant::now(), false);
        old.bg.hub.close_all();
    }

    /// An extension was installed or replaced while the browser runs: run its background once,
    /// with `onInstalled` when it is new or its version changed.
    pub(crate) fn arm_install(&mut self, id: &str) {
        let enabled = self.list.iter().any(|e| e.id == id && e.enabled);
        let Some(d) = self.data.get_mut(id) else {
            return;
        };
        if !enabled || !d.bg.has_background {
            return;
        }
        if let Some((reason, prev)) = d.bg.installed.take() {
            let mut details = json!({ "reason": reason });
            if let Some(p) = prev {
                details["previousVersion"] = json!(p);
            }
            d.bg.hub.queue_background("runtime.onInstalled", json!([details]));
        }
        d.bg.life.wake(Instant::now());
    }

    pub(crate) fn enabled_changed(&mut self, id: &str, enabled: bool) {
        let Some(d) = self.data.get_mut(id) else {
            return;
        };
        if enabled {
            if d.bg.has_background {
                d.bg.life.wake(Instant::now());
            }
            return;
        }
        if d.bg.life.phase() != Phase::Stopped {
            self.commands.push(BgCommand::Stop { ext_id: id.to_owned() });
        }
        d.bg.life.stopped(Instant::now(), false);
        d.bg.hub.close_all();
    }

    /// Browser start: runs the backgrounds that must run now. Persistent ones always, others
    /// when they listen for `onStartup`; a freshly added extension gets `onInstalled` instead.
    pub fn startup(&mut self) {
        let now = Instant::now();
        for ext in self.list.iter().filter(|e| e.enabled) {
            let Some(bg) = &ext.background else {
                continue;
            };
            let Some(d) = self.data.get_mut(&ext.id) else {
                continue;
            };
            if let Some((reason, prev)) = d.bg.installed.take() {
                let mut details = json!({ "reason": reason });
                if let Some(p) = prev {
                    details["previousVersion"] = json!(p);
                }
                d.bg.hub.queue_background("runtime.onInstalled", json!([details]));
                d.bg.life.wake(now);
            } else if d.bg.hub.to_background("runtime.onStartup", json!([])) {
                d.bg.life.wake(now);
            }
            if bg.persistent {
                d.bg.life.wake(now);
            }
        }
    }

    // ----- driving the background contexts -----

    /// URL of the page that hosts the extension's background.
    pub fn background_url(&self, ext_id: &str) -> Option<Url> {
        let ext = self.get(ext_id)?;
        Url::parse(&bg_url_string(ext)?).ok()
    }

    /// Starts and stops due now. Call on every host tick.
    pub fn background_commands(&mut self, now: Instant) -> Vec<BgCommand> {
        let mut out = std::mem::take(&mut self.commands);
        for ext in self.list.iter().filter(|e| e.enabled) {
            let Some(url) = bg_url_string(ext).and_then(|u| Url::parse(&u).ok()) else {
                continue;
            };
            let Some(d) = self.data.get_mut(&ext.id) else {
                continue;
            };
            d.bg.hub.sweep(now);
            d.bg.life.set_ports(d.bg.hub.bg_ports());
            d.bg.life.set_pending(d.bg.hub.pending_for(&Ctx::Background));
            match d.bg.life.poll(now) {
                Some(Command::Start) => out.push(BgCommand::Start { ext_id: ext.id.clone(), url }),
                Some(Command::Stop) => {
                    d.bg.hub.ctx_closed(&Ctx::Background);
                    out.push(BgCommand::Stop { ext_id: ext.id.clone() });
                }
                None => {}
            }
        }
        out
    }

    /// The host's background WebView went away on its own (page closed it, crashed).
    pub fn background_stopped(&mut self, ext_id: &str, now: Instant, crashed: bool) {
        if let Some(d) = self.data.get_mut(ext_id) {
            d.bg.life.stopped(now, crashed);
            d.bg.hub.ctx_closed(&Ctx::Background);
        }
    }

    /// Whether the extension's background is starting or running.
    pub fn background_active(&self, ext_id: &str) -> bool {
        self.data.get(ext_id).is_some_and(|d| d.bg.life.phase() != Phase::Stopped)
    }

    /// Extensions whose background is starting or running.
    pub fn active_backgrounds(&self) -> Vec<String> {
        self.list
            .iter()
            .filter(|e| self.background_active(&e.id))
            .map(|e| e.id.clone())
            .collect()
    }

    /// When `background_commands` or `fire_due_alarms` next has something to do.
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = (!self.commands.is_empty()).then_some(now);
        let mut note = |at: Option<Instant>| {
            if let Some(at) = at {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        };
        for ext in self.list.iter().filter(|e| e.enabled) {
            if let Some(d) = self.data.get(&ext.id) {
                note(d.bg.life.next_deadline(now));
                note(d.bg.hub.next_sweep());
            }
        }
        if let Some(ms) = self.next_alarm_ms() {
            let wall = unix_ms();
            note(Some(now + std::time::Duration::from_millis(ms.saturating_sub(wall))));
        }
        next
    }

    // ----- popup and tab lifecycle -----

    pub fn popup_opened(&mut self, ext_id: &str) {
        if let Some(d) = self.data.get_mut(ext_id) {
            d.bg.hub.ctx_closed(&Ctx::Popup);
        }
    }

    pub fn popup_closed(&mut self, ext_id: &str) {
        self.popup_opened(ext_id);
    }

    /// The tab's document is going away (navigation, unload, close): its content scripts are gone.
    pub fn tab_gone(&mut self, tab: u64) {
        for d in self.data.values_mut() {
            d.bg.hub.tab_gone(tab);
        }
    }

    /// The browser's tab list. After the first call, changes become `tabs.on*` events for the
    /// extensions that listen for them.
    pub fn set_tabs(&mut self, tabs: Vec<TabEntry>) {
        let old = std::mem::replace(&mut self.tabs, tabs);
        if !self.tabs_seen {
            self.tabs_seen = true;
            return;
        }
        let events = tabinfo::diff(&old, &self.tabs);
        if events.is_empty() {
            return;
        }
        let now = Instant::now();
        for event in &events {
            let gone = match event {
                tabinfo::TabEvent::Removed(id) => Some(*id),
                tabinfo::TabEvent::Updated { id, change, .. } if change["discarded"] == true => Some(*id),
                _ => None,
            };
            if let Some(tab) = gone {
                self.tab_gone(tab);
            }
            let (name, args) = event.to_event();
            for ext in self.list.iter().filter(|e| e.enabled) {
                if let Some(d) = self.data.get_mut(&ext.id) {
                    let targets = d.bg.hub.broadcast(name, args.clone(), None);
                    if targets.contains(&Ctx::Background) {
                        d.bg.life.wake(now);
                    }
                }
            }
        }
    }

    /// The toolbar button of an extension without a popup was clicked.
    pub fn action_clicked(&mut self, ext_id: &str, tab: Option<u64>) -> bool {
        let tab_obj = tab.and_then(|t| tab_json(&self.tabs, t));
        let Some(d) = self.data.get_mut(ext_id) else {
            return false;
        };
        let args = match tab_obj {
            Some(t) => json!([t]),
            None => json!([]),
        };
        let delivered = d.bg.hub.to_background("action.onClicked", args);
        if delivered {
            d.bg.life.wake(Instant::now());
        }
        delivered
    }

    // ----- alarms -----

    /// Queues `alarms.onAlarm` for every alarm that is due at `now_ms`. True if any fired.
    pub fn fire_due_alarms(&mut self, now_ms: u64) -> bool {
        let now = Instant::now();
        let mut any = false;
        for ext in self.list.iter().filter(|e| e.enabled) {
            let Some(d) = self.data.get_mut(&ext.id) else {
                continue;
            };
            if !d.bg.has_background {
                continue;
            }
            for alarm in d.bg.alarms.due(now_ms) {
                any = true;
                if d.bg.hub.to_background("alarms.onAlarm", json!([alarm.to_json()])) {
                    d.bg.life.wake(now);
                }
            }
            d.bg.save_if_dirty();
        }
        any
    }

    /// The earliest alarm of any enabled extension, in Unix milliseconds.
    pub fn next_alarm_ms(&self) -> Option<u64> {
        self.list
            .iter()
            .filter(|e| e.enabled)
            .filter_map(|e| self.data.get(&e.id))
            .filter(|d| d.bg.has_background)
            .filter_map(|d| d.bg.alarms.next_due())
            .min()
    }

    // ----- deliveries -----

    /// Contexts that have undelivered output since the last call.
    pub fn take_ready(&mut self) -> Vec<(String, Ctx)> {
        let mut out = Vec::new();
        for (id, d) in &mut self.data {
            for ctx in d.bg.hub.take_ready() {
                out.push((id.clone(), ctx));
            }
        }
        out
    }

    pub fn drain(&mut self, ext_id: &str, ctx: &Ctx) -> Vec<Value> {
        self.data
            .get_mut(ext_id)
            .map(|d| d.bg.hub.drain(ctx))
            .unwrap_or_default()
    }

    pub fn has_output(&self, ext_id: &str, ctx: &Ctx) -> bool {
        self.data.get(ext_id).is_some_and(|d| d.bg.hub.has_output(ctx))
    }

    /// A script started by `Effect::EvalInTab` reported back through its one-shot URL.
    pub fn exec_result(&mut self, ext_id: &str, eid: u64, params: &Value) -> bool {
        let Some(d) = self.data.get_mut(ext_id) else {
            return false;
        };
        let result = if let Some(e) = params.get("err").and_then(Value::as_str) {
            Err(e.to_owned())
        } else if params.get("u").and_then(Value::as_bool) == Some(true) {
            Ok(None)
        } else {
            Ok(Some(params.get("ok").cloned().unwrap_or(Value::Null)))
        };
        d.bg.life.activity(Instant::now());
        d.bg.hub.finish_exec(eid, result)
    }

    /// Bridge calls for messaging, tabs, alarms and scripting. `None` means the method is not
    /// one of these.
    pub(crate) fn rpc_background(
        &mut self,
        ext_id: &str,
        ctx: &RpcContext,
        method: &str,
        params: &Value,
        effects: &mut Vec<Effect>,
    ) -> Option<Result<Value, String>> {
        let ext = self.list.iter().find(|e| e.id == ext_id)?;
        let d = self.data.get_mut(ext_id)?;
        run_background_rpc(ext, d, &self.tabs, ctx, method, params, effects)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_background_rpc(
    ext: &Extension,
    d: &mut ExtData,
    tabs: &[TabEntry],
    ctx: &RpcContext,
    method: &str,
    params: &Value,
    effects: &mut Vec<Effect>,
) -> Option<Result<Value, String>> {
    let owned = matches!(
        method,
        "runtime.poll"
            | "runtime.listeners"
            | "runtime.sendMessage"
            | "runtime.respond"
            | "runtime.connect"
            | "runtime.contextClosed"
            | "port.post"
            | "port.disconnect"
            | "tabs.sendMessage"
            | "tabs.connect"
            | "tabs.get"
            | "tabs.remove"
            | "alarms.create"
            | "alarms.get"
            | "alarms.getAll"
            | "alarms.clear"
            | "alarms.clearAll"
            | "scripting.executeScript"
            | "scripting.insertCSS"
            | "scripting.removeCSS"
    ) || (method == "tabs.query" && !tabs.is_empty());
    if !owned {
        return None;
    }
    let now = Instant::now();
    let (c, top) = match caller_ctx(ctx) {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    if c != Ctx::Background {
        if d.bg.hub.is_dead(&c) {
            return Some(Err("The document is gone".into()));
        }
        d.bg.hub.register(&c, top);
    }
    if c == Ctx::Background && method != "runtime.poll" && method != "runtime.listeners" {
        d.bg.life.activity(now);
    }
    Some(dispatch(ext, d, tabs, ctx, &c, now, method, params, effects))
}

fn make_sender(ext: &Extension, d: &ExtData, tabs: &[TabEntry], ctx: &RpcContext, c: &Ctx) -> Sender {
    match c {
        Ctx::Background => Sender {
            ctx: c.clone(),
            url: bg_url_string(ext).unwrap_or_default(),
            tab: None,
            frame_id: 0,
        },
        Ctx::Popup => Sender { ctx: c.clone(), url: popup_url_string(ext), tab: None, frame_id: 0 },
        Ctx::Frame { tab, .. } => {
            let frame_id = d.bg.hub.frame_id(c);
            let entry_url = tabs
                .iter()
                .find(|t| t.id == *tab)
                .map(|t| t.url.clone())
                .or_else(|| ctx.tab.as_ref().map(|t| t.url.clone()))
                .unwrap_or_default();
            let url = if frame_id == 0 || ctx.sender_url.is_empty() {
                entry_url
            } else {
                ctx.sender_url.clone()
            };
            let tab_obj = tab_json(tabs, *tab).or_else(|| {
                ctx.tab.as_ref().map(|t| {
                    TabEntry {
                        id: t.id,
                        url: t.url.clone(),
                        title: t.title.clone(),
                        active: false,
                        pinned: false,
                        audible: false,
                        loaded: true,
                        loading: false,
                    }
                    .to_json(0)
                })
            });
            Sender { ctx: c.clone(), url, tab: tab_obj, frame_id }
        }
    }
}

fn events_param(params: &Value) -> Option<BTreeSet<String>> {
    params.get("events").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .filter(|s| s.len() <= 64)
            .take(256)
            .map(str::to_owned)
            .collect()
    })
}

fn set_events(d: &mut ExtData, c: &Ctx, params: &Value) {
    let Some(events) = events_param(params) else {
        return;
    };
    let changed = *c == Ctx::Background && d.bg.hub.bg_events() != Some(&events);
    d.bg.hub.set_events(c, events);
    if changed {
        d.bg.dirty = true;
        d.bg.save_if_dirty();
    }
}

fn wake_if_background(d: &mut ExtData, receivers: &[Ctx], now: Instant) {
    if receivers.contains(&Ctx::Background) {
        d.bg.life.wake(now);
    }
}

/// Where a message sent by `c` goes (`runtime.sendMessage` and `runtime.connect`).
fn runtime_targets(c: &Ctx) -> Vec<Ctx> {
    match c {
        Ctx::Background => vec![Ctx::Popup],
        Ctx::Popup => vec![Ctx::Background],
        Ctx::Frame { .. } => vec![Ctx::Background, Ctx::Popup],
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch(
    ext: &Extension,
    d: &mut ExtData,
    tabs: &[TabEntry],
    ctx: &RpcContext,
    c: &Ctx,
    now: Instant,
    method: &str,
    params: &Value,
    effects: &mut Vec<Effect>,
) -> Result<Value, String> {
    match method {
        "runtime.poll" => {
            set_events(d, c, params);
            if *c == Ctx::Background {
                d.bg.life.started(now);
            }
            Ok(Value::Array(d.bg.hub.drain(c)))
        }
        "runtime.listeners" => {
            set_events(d, c, params);
            Ok(Value::Null)
        }
        "runtime.contextClosed" => {
            if *c != Ctx::Background {
                d.bg.hub.ctx_closed(c);
            }
            Ok(Value::Null)
        }
        "runtime.sendMessage" => {
            let cid = u64_param(params, "cid")?;
            let message = params.get("message").cloned().unwrap_or(Value::Null);
            let from = make_sender(ext, d, tabs, ctx, c);
            let receivers = d.bg.hub.send_message(&from, cid, message, &runtime_targets(c), now)?;
            wake_if_background(d, &receivers, now);
            Ok(Value::Null)
        }
        "runtime.respond" => {
            let rid = u64_param(params, "rid")?;
            let answer = if params.get("none").and_then(Value::as_bool) == Some(true) {
                Answer::Closed
            } else {
                Answer::Value(params.get("v").cloned())
            };
            d.bg.hub.respond(c, rid, answer);
            Ok(Value::Null)
        }
        "runtime.connect" => {
            let lid = u64_param(params, "lid")?;
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let from = make_sender(ext, d, tabs, ctx, c);
            let (pid, receivers) = d.bg.hub.connect(&from, lid, name, &runtime_targets(c))?;
            wake_if_background(d, &receivers, now);
            Ok(json!({ "pid": pid }))
        }
        "port.post" => {
            let pid = u64_param(params, "pid")?;
            d.bg.hub.port_post(c, pid, params.get("msg").cloned().unwrap_or(Value::Null))?;
            if *c != Ctx::Background {
                d.bg.life.activity(now);
            }
            Ok(Value::Null)
        }
        "port.disconnect" => {
            let pid = u64_param(params, "pid")?;
            d.bg.hub.port_disconnect(c, pid);
            Ok(Value::Null)
        }
        "tabs.sendMessage" | "tabs.connect" => {
            let tab = u64_param(params, "tabId")?;
            let entry = tabs.iter().find(|t| t.id == tab).ok_or_else(|| format!("No tab with id: {tab}."))?;
            if !entry.loaded {
                return Err(NO_RECEIVER.into());
            }
            let frame = params.get("frameId").and_then(Value::as_u64).map(|f| f as u32);
            let targets = d.bg.hub.frames_of(tab, frame);
            let from = make_sender(ext, d, tabs, ctx, c);
            if method == "tabs.sendMessage" {
                let cid = u64_param(params, "cid")?;
                let message = params.get("message").cloned().unwrap_or(Value::Null);
                d.bg.hub.send_message(&from, cid, message, &targets, now)?;
                Ok(Value::Null)
            } else {
                let lid = u64_param(params, "lid")?;
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let (pid, _) = d.bg.hub.connect(&from, lid, name, &targets)?;
                Ok(json!({ "pid": pid }))
            }
        }
        "tabs.query" => tabinfo::query(tabs, params).map(Value::Array),
        "tabs.get" => {
            let tab = u64_param(params, "tabId")?;
            tab_json(tabs, tab).ok_or_else(|| format!("No tab with id: {tab}."))
        }
        "tabs.remove" => {
            let ids: Vec<u64> = match params.get("tabIds") {
                Some(Value::Number(n)) => n.as_u64().into_iter().collect(),
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_u64).collect(),
                _ => return Err(bad("tabIds")),
            };
            if let Some(missing) = ids.iter().find(|id| !tabs.iter().any(|t| t.id == **id)) {
                return Err(format!("No tab with id: {missing}."));
            }
            effects.extend(ids.into_iter().map(|tab| Effect::CloseTab { tab }));
            Ok(Value::Null)
        }
        "alarms.create" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            d.bg.alarms.create(name, params.get("info").unwrap_or(&Value::Null), unix_ms())?;
            d.bg.save_if_dirty();
            Ok(Value::Null)
        }
        "alarms.get" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            Ok(d.bg.alarms.get(name).map_or(Value::Null, |a| a.to_json()))
        }
        "alarms.getAll" => Ok(Value::Array(d.bg.alarms.all().iter().map(|a| a.to_json()).collect())),
        "alarms.clear" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let cleared = d.bg.alarms.clear(name);
            d.bg.save_if_dirty();
            Ok(json!(cleared))
        }
        "alarms.clearAll" => {
            let cleared = d.bg.alarms.clear_all();
            d.bg.save_if_dirty();
            Ok(json!(cleared))
        }
        "scripting.executeScript" | "scripting.insertCSS" | "scripting.removeCSS" => {
            let cid = u64_param(params, "cid")?;
            let inj = params.get("injection").ok_or_else(|| bad("injection"))?;
            let tab = target_tab(inj, tabs)?;
            let css = method != "scripting.executeScript";
            let body = if css {
                let mut text = String::new();
                if let Some(t) = inj.get("css").and_then(Value::as_str) {
                    text.push_str(t);
                }
                text.push_str(&read_ext_files(&ext.dir, &string_array(inj.get("files")))?.join("\n"));
                css_body(&ext.id, &text, method == "scripting.removeCSS")
            } else {
                function_body(&ext.dir, inj)?
            };
            let eid = d.bg.hub.begin_exec(c, cid, now, css);
            effects.push(Effect::EvalInTab { tab, eid, script: exec_wrapper(&body) });
            Ok(Value::Null)
        }
        _ => Err(crate::rpc::UNSUPPORTED.into()),
    }
}

fn js_str(s: &str) -> String {
    crate::js::literal(&Value::String(s.to_owned()))
}

fn css_body(ext_id: &str, css: &str, remove: bool) -> String {
    let (id, css) = (js_str(ext_id), js_str(css));
    if remove {
        format!(
            "var all = document.querySelectorAll('style[data-friebrogz-ext]'), i;\n\
             for (i = 0; i < all.length; i++) {{ if (all[i].getAttribute('data-friebrogz-ext') === {id} && all[i].textContent === {css}) {{ all[i].remove(); break; }} }}\n\
             return undefined;"
        )
    } else {
        format!(
            "var s = document.createElement('style'); s.setAttribute('data-friebrogz-ext', {id}); s.textContent = {css};\n\
             (document.head || document.documentElement).appendChild(s);\n\
             return undefined;"
        )
    }
}

fn function_body(dir: &Path, inj: &Value) -> Result<String, String> {
    let func = inj.get("func").and_then(Value::as_str);
    let files = string_array(inj.get("files"));
    match (func, files.is_empty()) {
        (Some(f), true) => {
            let args = inj.get("args").cloned().unwrap_or_else(|| json!([]));
            if !args.is_array() {
                return Err(bad("args"));
            }
            Ok(format!("return ({f}).apply(null, {});", crate::js::literal(&args)))
        }
        (None, false) => {
            let mut body = String::new();
            for src in read_ext_files(dir, &files)? {
                body.push_str("(function () {\n");
                body.push_str(&src);
                body.push_str("\n})();\n");
            }
            body.push_str("return undefined;");
            Ok(body)
        }
        _ => Err("Exactly one of 'func' and 'files' must be specified.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_keys_are_checked() {
        assert_eq!(parse_ctx_key("tabc123"), Some((true, "abc123".into())));
        assert_eq!(parse_ctx_key("sX"), Some((false, "X".into())));
        for bad in ["", "t", "xabc", "tab c", "t../", &format!("t{}", "a".repeat(49))] {
            assert_eq!(parse_ctx_key(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn content_scripts_are_limited_to_messaging_and_storage() {
        for ok in ["runtime.sendMessage", "runtime.poll", "port.post", "storage.local.get", "storage.session.set"] {
            assert!(allowed(Caller::Content, ok), "{ok}");
        }
        for no in [
            "tabs.query",
            "tabs.create",
            "tabs.sendMessage",
            "scripting.executeScript",
            "alarms.create",
            "action.setBadgeText",
            "declarativeNetRequest.updateDynamicRules",
            "window.close",
        ] {
            assert!(!allowed(Caller::Content, no), "{no}");
            assert!(allowed(Caller::Background, no));
            assert!(allowed(Caller::Popup, no));
        }
    }

    #[test]
    fn exec_wrapper_embeds_the_body_and_the_placeholder_once() {
        let js = exec_wrapper("return 1;");
        assert_eq!(js.matches(EXEC_URL_PLACEHOLDER).count(), 1);
        assert!(js.contains("return 1;"));
    }

    #[test]
    fn function_bodies_need_exactly_one_of_func_and_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.js"), "window.x = 1;").unwrap();
        let body = function_body(dir.path(), &json!({"func": "(a, b) => a + b", "args": [1, 2]})).unwrap();
        assert_eq!(body, "return ((a, b) => a + b).apply(null, [1,2]);");
        let body = function_body(dir.path(), &json!({"files": ["a.js"]})).unwrap();
        assert!(body.contains("window.x = 1;") && body.ends_with("return undefined;"));
        assert!(function_body(dir.path(), &json!({})).is_err());
        assert!(function_body(dir.path(), &json!({"func": "()=>1", "files": ["a.js"]})).is_err());
        assert!(function_body(dir.path(), &json!({"files": ["missing.js"]})).unwrap_err().starts_with("Could not load"));
        assert!(function_body(dir.path(), &json!({"files": ["../etc/passwd"]})).is_err());
        assert!(function_body(dir.path(), &json!({"func": "()=>1", "args": 3})).is_err());
    }

    #[test]
    fn css_bodies_tag_the_style_with_the_extension() {
        let add = css_body("extid", "a{color:red}", false);
        assert!(add.contains("data-friebrogz-ext") && add.contains("\"a{color:red}\""));
        let del = css_body("extid", "a{color:red}", true);
        assert!(del.contains(".remove()"));
    }
}
