//! The page/extension to browser RPC bridge (CONTRACT.md "Bridge"): tokens, request parsing,
//! authentication, rate limiting and response bodies. Pure apart from token generation.

use std::collections::HashMap;
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD_INDIFFERENT;
use serde_json::{Value, json};
use url::Url;

use crate::ratelimit::RateLimiter;

pub const RPC_HOST: &str = "friebrogz.internal";
/// The endpoint scripts append `?t=..&m=..&p=..` to.
pub const RPC_BASE: &str = "https://friebrogz.internal/rpc";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Principal {
    Internal,
    Extension(String),
}

/// One random token per principal for this run.
pub struct Tokens {
    internal: String,
    by_ext: HashMap<String, String>,
    by_token: HashMap<String, Principal>,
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
            by_token,
        }
    }

    pub fn internal(&self) -> &str {
        &self.internal
    }

    /// The extension's token, created on first use.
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

/// Longest request URL `dispatch` looks at. The payload travels in the URL, so this bounds how
/// much a page can make the main thread decode (legitimate calls stay far below it). Checked
/// before the query is parsed, so a caller without a valid token cannot trigger the decoding.
pub const MAX_RPC_URL_BYTES: usize = 8 * 1024 * 1024;

pub type Handler<'a> = dyn FnMut(&Principal, &str, Value) -> Result<Value, String> + 'a;

/// Answers one request to `friebrogz.internal`: `(status, body)`. Paths other than `/rpc` are
/// 404. Every RPC outcome, errors included, is a 200 with `{"ok":..}` or `{"err":".."}`.
/// `handler` runs only for an authenticated, in-limit, well-formed call.
pub fn dispatch(
    url: &Url,
    tokens: &Tokens,
    limiter: &mut RateLimiter,
    now: Instant,
    handler: &mut Handler<'_>,
) -> (u16, Vec<u8>) {
    if url.path() != "/rpc" {
        return (404, Vec::new());
    }
    if url.as_str().len() > MAX_RPC_URL_BYTES {
        return (200, response_body(Err("request too large".to_owned())));
    }
    let (mut t, mut m, mut p) = (None, None, None);
    for (k, v) in url.query_pairs() {
        let slot = match k.as_ref() {
            "t" => &mut t,
            "m" => &mut m,
            "p" => &mut p,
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
        return (200, response_body(Err("rate limited".to_owned())));
    }
    let Some(principal) = principal else {
        return (200, response_body(Err("unauthorized".to_owned())));
    };
    let Some(method) = m.as_deref().filter(|m| !m.is_empty()) else {
        return (200, response_body(Err("bad request".to_owned())));
    };
    let params = match p.as_deref() {
        None | Some("") => Value::Null,
        Some(p) => match base64url_decode(p).and_then(|b| serde_json::from_slice(&b).ok()) {
            Some(v) => v,
            None => return (200, response_body(Err("bad request".to_owned()))),
        },
    };
    (200, response_body(handler(principal, method, params)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn encode(s: &str) -> String {
        URL_SAFE_NO_PAD_INDIFFERENT.encode(s.as_bytes())
    }

    fn call(url: &str, tokens: &Tokens, limiter: &mut RateLimiter) -> (u16, Value, Vec<(Principal, String)>) {
        let mut seen = Vec::new();
        let (status, body) = {
            let mut handler = |p: &Principal, m: &str, params: Value| {
                seen.push((p.clone(), m.to_owned()));
                if m == "fail" { Err("nope".to_owned()) } else { Ok(params) }
            };
            dispatch(&Url::parse(url).unwrap(), tokens, limiter, Instant::now(), &mut handler)
        };
        let json = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
        (status, json, seen)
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
