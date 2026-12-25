//! The page/extension to browser RPC bridge (CONTRACT.md "Bridge"): tokens, request parsing,
//! authentication, rate limiting and response bodies. Pure apart from token generation.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD_INDIFFERENT;
use serde_json::{Value, json};
use url::Url;

use crate::ratelimit::RateLimiter;

pub const RPC_HOST: &str = "friebrogz.internal";
/// The endpoint scripts append `?t=..&m=..&p=..` to.
pub const RPC_BASE: &str = "https://friebrogz.internal/rpc";
/// One-shot tokens that scripts started by `scripting.executeScript` report back with.
const MAX_EXEC_TOKENS: usize = 256;
/// Longest document key the bridge accepts in `c`.
const MAX_CTX_KEY: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Principal {
    Internal,
    /// The extension's own pages (popup, background). The token never reaches a web page.
    Extension(String),
    /// The extension's content scripts. They run in the page's JS world, so the page can learn
    /// this token; it only opens what content scripts may do anyway.
    Content(String),
    /// A script the browser injected with `scripting.*`; valid for one result.
    Exec { ext: String, eid: u64 },
}

/// One random token per principal for this run.
pub struct Tokens {
    internal: String,
    by_ext: HashMap<String, String>,
    by_content: HashMap<String, String>,
    by_token: HashMap<String, Principal>,
    exec_order: VecDeque<String>,
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random source is unavailable");
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
    }
    out
}

impl Tokens {
    pub fn new() -> Tokens {
        let internal = random_token();
        let mut by_token = HashMap::new();
        by_token.insert(internal.clone(), Principal::Internal);
        Tokens {
            internal,
            by_ext: HashMap::new(),
            by_content: HashMap::new(),
            by_token,
            exec_order: VecDeque::new(),
        }
    }

    pub fn internal(&self) -> &str {
        &self.internal
    }

    /// The token of the extension's own pages, created on first use.
    pub fn token_for(&mut self, ext_id: &str) -> String {
        if let Some(t) = self.by_ext.get(ext_id) {
            return t.clone();
        }
        let token = random_token();
        self.by_ext.insert(ext_id.to_owned(), token.clone());
        self.by_token
            .insert(token.clone(), Principal::Extension(ext_id.to_owned()));
        token
    }

    /// The token handed to the extension's content scripts, created on first use.
    pub fn content_token_for(&mut self, ext_id: &str) -> String {
        if let Some(t) = self.by_content.get(ext_id) {
            return t.clone();
        }
        let token = random_token();
        self.by_content.insert(ext_id.to_owned(), token.clone());
        self.by_token
            .insert(token.clone(), Principal::Content(ext_id.to_owned()));
        token
    }

    /// A fresh single-use token for the script `eid` of `ext`. The oldest ones are forgotten
    /// when too many are outstanding.
    pub fn exec_token(&mut self, ext_id: &str, eid: u64) -> String {
        let token = random_token();
        self.by_token
            .insert(token.clone(), Principal::Exec { ext: ext_id.to_owned(), eid });
        self.exec_order.push_back(token.clone());
        while self.exec_order.len() > MAX_EXEC_TOKENS {
            if let Some(old) = self.exec_order.pop_front() {
                self.by_token.remove(&old);
            }
        }
        token
    }

    /// Retires the token of a script that has reported.
    pub fn consume_exec(&mut self, ext_id: &str, eid: u64) {
        let gone = Principal::Exec { ext: ext_id.to_owned(), eid };
        self.by_token.retain(|_, p| *p != gone);
        let live = &self.by_token;
        self.exec_order.retain(|t| live.contains_key(t));
    }

    pub fn principal(&self, token: &str) -> Option<&Principal> {
        self.by_token.get(token)
    }
}

impl Default for Tokens {
    fn default() -> Self {
        Tokens::new()
    }
}

/// Every request to this host is answered by the app and never reaches DNS or the blocker.
pub fn is_internal(url: &Url) -> bool {
    url.host_str() == Some(RPC_HOST)
}

pub fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD_INDIFFERENT.decode(input).ok()
}

pub fn response_body(result: Result<Value, String>) -> Vec<u8> {
    let value = match result {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": e }),
    };
    serde_json::to_vec(&value).unwrap_or_else(|_| br#"{"err":"internal error"}"#.to_vec())
}

/// What the handler decided for one call.
pub enum Reply {
    Done(Result<Value, String>),
    /// Answer later: the app keeps the request open (`runtime.poll`).
    Hold,
}

/// Longest request URL `dispatch` looks at. The payload travels in the URL, so this bounds how
/// much a page can make the main thread decode (legitimate calls stay far below it). Checked
/// before the query is parsed, so a caller without a valid token cannot trigger the decoding.
pub const MAX_RPC_URL_BYTES: usize = 8 * 1024 * 1024;

/// What `dispatch` decided for one request.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Done(u16, Vec<u8>),
    Hold,
}

/// `(principal, method, params, document key)`. The key is whatever the page put in `c`,
/// empty when absent or oversized; the handler validates it.
pub type Handler<'a> = dyn FnMut(&Principal, &str, Value, &str) -> Reply + 'a;

/// Answers one request to `friebrogz.internal`. Paths other than `/rpc` are 404. Every RPC
/// outcome, errors included, is a 200 with `{"ok":..}` or `{"err":".."}`. `handler` runs only
/// for an authenticated, in-limit, well-formed call.
pub fn dispatch(
    url: &Url,
    tokens: &Tokens,
    limiter: &mut RateLimiter,
    now: Instant,
    handler: &mut Handler<'_>,
) -> Answer {
    let done = |status: u16, body: Vec<u8>| Answer::Done(status, body);
    if url.path() != "/rpc" {
        return done(404, Vec::new());
    }
    if url.as_str().len() > MAX_RPC_URL_BYTES {
        return done(200, response_body(Err("request too large".to_owned())));
    }
    let (mut t, mut m, mut p, mut c) = (None, None, None, None);
    for (k, v) in url.query_pairs() {
        let slot = match k.as_ref() {
            "t" => &mut t,
            "m" => &mut m,
            "p" => &mut p,
            "c" => &mut c,
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(v);
        }
    }
    let principal = t.as_deref().and_then(|t| tokens.principal(t));
    // Unknown tokens share one bucket so they cannot grow the limiter.
    let key = if principal.is_some() { t.as_deref().unwrap_or("") } else { "" };
    if !limiter.allow(key, now) {
        return done(200, response_body(Err("rate limited".to_owned())));
    }
    let Some(principal) = principal else {
        return done(200, response_body(Err("unauthorized".to_owned())));
    };
    let Some(method) = m.as_deref().filter(|m| !m.is_empty()) else {
        return done(200, response_body(Err("bad request".to_owned())));
    };
    let params = match p.as_deref() {
        None | Some("") => Value::Null,
        Some(p) => match base64url_decode(p).and_then(|b| serde_json::from_slice(&b).ok()) {
            Some(v) => v,
            None => return done(200, response_body(Err("bad request".to_owned()))),
        },
    };
    let ckey = c.as_deref().filter(|c| c.len() <= MAX_CTX_KEY).unwrap_or("");
    match handler(principal, method, params, ckey) {
        Reply::Done(result) => done(200, response_body(result)),
        Reply::Hold => Answer::Hold,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn encode(s: &str) -> String {
        URL_SAFE_NO_PAD_INDIFFERENT.encode(s.as_bytes())
    }

    fn call(url: &str, tokens: &Tokens, limiter: &mut RateLimiter) -> (u16, Value, Vec<(Principal, String)>) {
        let (status, json, seen, _) = call_c(url, tokens, limiter);
        (status, json, seen)
    }

    /// Also returns the document keys the handler saw.
    fn call_c(
        url: &str,
        tokens: &Tokens,
        limiter: &mut RateLimiter,
    ) -> (u16, Value, Vec<(Principal, String)>, Vec<String>) {
        let mut seen = Vec::new();
        let mut keys = Vec::new();
        let answer = {
            let mut handler = |p: &Principal, m: &str, params: Value, c: &str| {
                seen.push((p.clone(), m.to_owned()));
                keys.push(c.to_owned());
                match m {
                    "fail" => Reply::Done(Err("nope".to_owned())),
                    "hold" => Reply::Hold,
                    _ => Reply::Done(Ok(params)),
                }
            };
            dispatch(&Url::parse(url).unwrap(), tokens, limiter, Instant::now(), &mut handler)
        };
        let (status, body) = match answer {
            Answer::Done(status, body) => (status, body),
            Answer::Hold => (0, Vec::new()),
        };
        let json = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
        (status, json, seen, keys)
    }

    fn limiter() -> RateLimiter {
        RateLimiter::new(200, Duration::from_secs(1))
    }

    #[test]
    fn tokens_are_32_hex_and_stable_per_principal() {
        let mut t = Tokens::new();
        let a = t.token_for("ext-a");
        assert_eq!(t.internal().len(), 32);
        assert!(t.internal().bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(a.len(), 32);
        assert_eq!(t.token_for("ext-a"), a);
        assert_ne!(t.token_for("ext-b"), a);
        assert_ne!(a, t.internal());
        assert_eq!(t.principal(&a), Some(&Principal::Extension("ext-a".into())));
        assert_eq!(t.principal(t.internal()), Some(&Principal::Internal));
        assert_eq!(t.principal("0".repeat(32).as_str()), None);
    }

    #[test]
    fn content_scripts_get_their_own_token_apart_from_the_extension_pages() {
        let mut t = Tokens::new();
        let page = t.token_for("ext-a");
        let content = t.content_token_for("ext-a");
        assert_ne!(page, content);
        assert_eq!(t.content_token_for("ext-a"), content);
        assert_eq!(t.principal(&content), Some(&Principal::Content("ext-a".into())));
        assert_eq!(t.principal(&page), Some(&Principal::Extension("ext-a".into())));
        assert_ne!(t.content_token_for("ext-b"), content);
    }

    #[test]
    fn exec_tokens_are_single_use_and_bounded() {
        let mut t = Tokens::new();
        let a = t.exec_token("ext", 1);
        let b = t.exec_token("ext", 2);
        assert_eq!(t.principal(&a), Some(&Principal::Exec { ext: "ext".into(), eid: 1 }));
        t.consume_exec("ext", 1);
        assert_eq!(t.principal(&a), None);
        assert!(t.principal(&b).is_some(), "other scripts keep theirs");
        t.consume_exec("ext", 1);
        t.consume_exec("other", 2);
        assert!(t.principal(&b).is_some());

        let first = t.exec_token("ext", 10);
        for i in 0..MAX_EXEC_TOKENS as u64 {
            t.exec_token("ext", 100 + i);
        }
        assert_eq!(t.principal(&first), None, "the oldest are forgotten");
        assert_eq!(t.principal(&b), None);
        let last = t.exec_token("ext", 999);
        assert!(t.principal(&last).is_some());
        assert!(t.exec_order.len() <= MAX_EXEC_TOKENS);
    }

    #[test]
    fn large_utf8_payload_round_trips() {
        let text = "Привет, мир! 日本語 😀 \"quoted\" \\ ".repeat(20_000);
        let payload = serde_json::to_string(&json!({ "text": text })).unwrap();
        assert!(payload.len() > 600_000);
        let tokens = Tokens::new();
        let url = format!(
            "https://friebrogz.internal/rpc?t={}&m=echo&p={}",
            tokens.internal(),
            encode(&payload)
        );
        let (status, body, seen) = call(&url, &tokens, &mut limiter());
        assert_eq!(status, 200);
        assert_eq!(body["ok"]["text"].as_str().unwrap(), text);
        assert_eq!(seen, vec![(Principal::Internal, "echo".to_owned())]);
    }

    #[test]
    fn base64url_accepts_url_alphabet_and_rejects_garbage() {
        let bytes: Vec<u8> = (0..=255).collect();
        let enc = URL_SAFE_NO_PAD_INDIFFERENT.encode(&bytes);
        assert!(enc.contains('-') || enc.contains('_'));
        assert_eq!(base64url_decode(&enc), Some(bytes));
        assert_eq!(base64url_decode("a+b/"), None);
        assert_eq!(base64url_decode("!!!"), None);
    }

    #[test]
    fn auth_and_dispatch() {
        let mut tokens = Tokens::new();
        let ext = tokens.token_for("abc");
        let mut l = limiter();

        let (s, b, seen) = call("https://friebrogz.internal/rpc?t=deadbeef&m=x", &tokens, &mut l);
        assert_eq!((s, b), (200, json!({"err": "unauthorized"})));
        assert!(seen.is_empty());

        let (s, b, seen) = call("https://friebrogz.internal/rpc?m=x", &tokens, &mut l);
        assert_eq!((s, b), (200, json!({"err": "unauthorized"})));
        assert!(seen.is_empty());

        let url = format!("https://friebrogz.internal/rpc?t={ext}&m=storage.get&p={}", encode(r#"{"k":[1,2]}"#));
        let (s, b, seen) = call(&url, &tokens, &mut l);
        assert_eq!((s, b), (200, json!({"ok": {"k": [1, 2]}})));
        assert_eq!(seen, vec![(Principal::Extension("abc".into()), "storage.get".to_owned())]);

        let (_, b, _) = call(&format!("https://friebrogz.internal/rpc?t={ext}&m=nop"), &tokens, &mut l);
        assert_eq!(b, json!({"ok": null}), "absent payload is null");

        let (_, b, _) = call(&format!("https://friebrogz.internal/rpc?t={ext}&m=fail"), &tokens, &mut l);
        assert_eq!(b, json!({"err": "nope"}));

        let (_, b, seen) = call(&format!("https://friebrogz.internal/rpc?t={ext}&m=x&p=%%%"), &tokens, &mut l);
        assert_eq!(b, json!({"err": "bad request"}));
        assert!(seen.is_empty());

        let (_, b, seen) = call(&format!("https://friebrogz.internal/rpc?t={ext}&m=x&p={}", encode("{not json")), &tokens, &mut l);
        assert_eq!(b, json!({"err": "bad request"}));
        assert!(seen.is_empty());

        let (_, b, seen) = call(&format!("https://friebrogz.internal/rpc?t={ext}"), &tokens, &mut l);
        assert_eq!(b, json!({"err": "bad request"}));
        assert!(seen.is_empty());
    }

    #[test]
    fn the_document_key_is_passed_through_and_bounded() {
        let mut tokens = Tokens::new();
        let tok = tokens.content_token_for("abc");
        let mut l = limiter();
        let (_, _, seen, keys) = call_c(&format!("https://friebrogz.internal/rpc?t={tok}&c=tabc123&m=x"), &tokens, &mut l);
        assert_eq!(seen, vec![(Principal::Content("abc".into()), "x".to_owned())]);
        assert_eq!(keys, ["tabc123"]);
        let (_, _, _, keys) = call_c(&format!("https://friebrogz.internal/rpc?t={tok}&m=x"), &tokens, &mut l);
        assert_eq!(keys, [""], "absent");
        let long = "a".repeat(MAX_CTX_KEY + 1);
        let (_, _, _, keys) = call_c(&format!("https://friebrogz.internal/rpc?t={tok}&c={long}&m=x"), &tokens, &mut l);
        assert_eq!(keys, [""], "oversized keys are dropped");
    }

    #[test]
    fn a_handler_can_hold_the_request() {
        let tokens = Tokens::new();
        let url = Url::parse(&format!("https://friebrogz.internal/rpc?t={}&m=hold", tokens.internal())).unwrap();
        let mut handler = |_: &Principal, _: &str, _: Value, _: &str| Reply::Hold;
        let answer = dispatch(&url, &tokens, &mut limiter(), Instant::now(), &mut handler);
        assert_eq!(answer, Answer::Hold);
    }

    #[test]
    fn oversized_urls_are_refused_before_the_query_is_parsed() {
        let mut tokens = Tokens::new();
        let ext = tokens.token_for("abc");
        let padding = "A".repeat(MAX_RPC_URL_BYTES);
        for token in [ext.as_str(), "deadbeef"] {
            let url = format!("https://friebrogz.internal/rpc?t={token}&m=x&p={padding}");
            let (status, body, seen) = call(&url, &tokens, &mut limiter());
            assert_eq!((status, body), (200, json!({"err": "request too large"})));
            assert!(seen.is_empty(), "the handler must not run");
        }
    }

    #[test]
    fn other_paths_are_404() {
        let tokens = Tokens::new();
        for path in ["/", "/rpc/x", "/favicon.ico"] {
            let (s, _, seen) = call(&format!("https://friebrogz.internal{path}?t={}&m=x", tokens.internal()), &tokens, &mut limiter());
            assert_eq!(s, 404, "{path}");
            assert!(seen.is_empty());
        }
    }

    #[test]
    fn rate_limit_applies_per_token() {
        let mut tokens = Tokens::new();
        let ext = tokens.token_for("abc");
        let mut l = RateLimiter::new(2, Duration::from_secs(60));
        let url = format!("https://friebrogz.internal/rpc?t={ext}&m=x");
        assert_eq!(call(&url, &tokens, &mut l).1, json!({"ok": null}));
        assert_eq!(call(&url, &tokens, &mut l).1, json!({"ok": null}));
        let (_, b, seen) = call(&url, &tokens, &mut l);
        assert_eq!(b, json!({"err": "rate limited"}));
        assert!(seen.is_empty());
        let internal = format!("https://friebrogz.internal/rpc?t={}&m=x", tokens.internal());
        assert_eq!(call(&internal, &tokens, &mut l).1, json!({"ok": null}));
    }

    #[test]
    fn internal_host_detection() {
        assert!(is_internal(&Url::parse("https://friebrogz.internal/rpc").unwrap()));
        assert!(is_internal(&Url::parse("http://FRIEBROGZ.internal/x").unwrap()));
        assert!(!is_internal(&Url::parse("https://evil.friebrogz.internal/rpc").unwrap()));
        assert!(!is_internal(&Url::parse("https://example.com/friebrogz.internal").unwrap()));
    }
}
