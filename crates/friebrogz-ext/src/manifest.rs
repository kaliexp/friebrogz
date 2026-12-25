//! manifest.json parsing, validation, localization and extension IDs.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::ExtError;
use crate::i18n::{self, Messages};
use crate::util;

/// Removes `//` and `/* */` comments outside of strings.
fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Parses and validates a manifest. Tolerates a BOM and comments.
pub fn parse(bytes: &[u8]) -> Result<Value, ExtError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| ExtError::BadManifest(format!("manifest.json is not UTF-8: {e}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(first) => serde_json::from_str(&strip_comments(text))
            .map_err(|_| ExtError::BadManifest(format!("manifest.json: {first}")))?,
    };
    validate(&value)?;
    Ok(value)
}

/// Checks `manifest_version` (2 or 3), `name` and `version`.
pub fn validate(v: &Value) -> Result<(), ExtError> {
    if !v.is_object() {
        return Err(ExtError::BadManifest("manifest is not an object".into()));
    }
    match v.get("manifest_version").and_then(Value::as_u64) {
        Some(2 | 3) => {}
        _ => {
            return Err(ExtError::BadManifest(
                "manifest_version must be 2 or 3".into(),
            ));
        }
    }
    for key in ["name", "version"] {
        match v.get(key).and_then(Value::as_str) {
            Some(s) if !s.trim().is_empty() => {}
            _ => return Err(ExtError::BadManifest(format!("missing \"{key}\""))),
        }
    }
    Ok(())
}

pub fn manifest_version(v: &Value) -> u8 {
    v.get("manifest_version")
        .and_then(Value::as_u64)
        .map_or(2, |n| n as u8)
}

pub fn default_locale(v: &Value) -> Option<&str> {
    v.get("default_locale").and_then(Value::as_str)
}

/// Returns a copy of the manifest with `__MSG_x__` replaced in every string.
pub fn localize(v: &Value, msgs: &Messages) -> Value {
    match v {
        Value::String(s) => Value::String(i18n::substitute(msgs, s)),
        Value::Array(a) => Value::Array(a.iter().map(|x| localize(x, msgs)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), localize(x, msgs)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn str_field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `action.default_popup` (MV3) or `browser_action`/`page_action.default_popup` (MV2).
pub fn popup(v: &Value) -> Option<String> {
    let keys: &[&str] = if manifest_version(v) == 3 {
        &["action"]
    } else {
        &["browser_action", "page_action"]
    };
    keys.iter().find_map(|k| {
        let p = v.get(*k)?.get("default_popup")?.as_str()?;
        let p = p.trim_start_matches('/');
        (!p.is_empty()).then(|| p.to_string())
    })
}

fn is_host_pattern(s: &str) -> bool {
    s == "<all_urls>" || s.contains("://") || s.starts_with('*')
}

/// Splits permissions into API permissions and host patterns (`host_permissions`, plus hosts
/// listed in MV2 `permissions`).
pub fn permissions(v: &Value) -> (Vec<String>, Vec<String>) {
    let list = |key: &str| -> Vec<String> {
        v.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut perms = Vec::new();
    let mut hosts = list("host_permissions");
    for p in list("permissions") {
        if is_host_pattern(&p) {
            hosts.push(p);
        } else {
            perms.push(p);
        }
    }
    (perms, hosts)
}

fn collect_icons(v: Option<&Value>, out: &mut Vec<(u32, String)>) {
    match v {
        Some(Value::String(p)) => out.push((0, p.clone())),
        Some(Value::Object(o)) => {
            for (size, p) in o {
                if let (Ok(n), Some(p)) = (size.parse::<u32>(), p.as_str()) {
                    out.push((n, p.to_string()));
                }
            }
        }
        _ => {}
    }
}

/// Best icon: the smallest one of at least 32px, otherwise the largest available.
/// Looks at `icons` first and at the action `default_icon` when that is missing.
pub fn icon(dir: &Path, v: &Value) -> Option<PathBuf> {
    let mut cands = Vec::new();
    collect_icons(v.get("icons"), &mut cands);
    if cands.is_empty() {
        for k in ["action", "browser_action", "page_action"] {
            collect_icons(v.get(k).and_then(|a| a.get("default_icon")), &mut cands);
        }
    }
    cands.sort_by_key(|(n, _)| *n);
    let pick = cands
        .iter()
        .find(|(n, _)| *n >= 32)
        .or_else(|| cands.last())?;
    util::resolve_in(dir, &pick.1)?;
    util::join_rel(dir, &pick.1)
}

fn nibbles(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push((b'a' + (b >> 4)) as char);
        s.push((b'a' + (b & 0xf)) as char);
    }
    s
}

/// Chrome's ID algorithm: first 16 bytes of the SHA-256, nibbles mapped to a-p.
pub fn id_from_bytes(data: &[u8]) -> String {
    let h = Sha256::digest(data);
    nibbles(&h[..16])
}

/// Maps a 16-byte CRX ID to its 32-letter form.
pub fn id_from_crx_id(raw: &[u8]) -> Option<String> {
    (raw.len() == 16).then(|| nibbles(raw))
}

/// True for 32 letters in a-p.
pub fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// ID from the manifest `key` (base64 DER public key).
pub fn key_id(v: &Value) -> Option<String> {
    let key: String = v
        .get("key")?
        .as_str()?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    match base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT.decode(key) {
        Ok(der) if !der.is_empty() => Some(id_from_bytes(&der)),
        _ => {
            log::warn!("manifest key is not valid base64");
            None
        }
    }
}

/// Firefox add-on ID, if any.
pub fn gecko_id(v: &Value) -> Option<&str> {
    ["browser_specific_settings", "applications"]
        .iter()
        .find_map(|k| v.get(*k)?.get("gecko")?.get("id")?.as_str())
        .filter(|s| !s.is_empty())
}

/// ID order: CRX header ID, manifest `key`, Gecko ID, then SHA-256 of `fallback_path`.
pub fn derive_id(v: &Value, crx_id: Option<String>, fallback_path: &Path) -> String {
    crx_id
        .or_else(|| key_id(v))
        .or_else(|| gecko_id(v).map(|g| id_from_bytes(g.as_bytes())))
        .unwrap_or_else(|| id_from_bytes(fallback_path.to_string_lossy().as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_and_bom() {
        let src = "\u{feff}{ // c\n \"manifest_version\": 3, /* x */ \"name\": \"a//b\", \"version\": \"1\" }";
        let v = parse(src.as_bytes()).unwrap();
        assert_eq!(v["name"], "a//b");
    }

    #[test]
    fn validation() {
        assert!(parse(br#"{"manifest_version":1,"name":"a","version":"1"}"#).is_err());
        assert!(parse(br#"{"manifest_version":3,"version":"1"}"#).is_err());
        assert!(parse(br#"{"manifest_version":3,"name":"a"}"#).is_err());
        assert!(parse(br#"{"manifest_version":2,"name":"a","version":"1"}"#).is_ok());
        assert!(parse(b"[]").is_err());
        assert!(parse(b"nope").is_err());
    }

    #[test]
    fn ids() {
        let id = id_from_bytes(b"x");
        assert!(valid_id(&id));
        assert!(!valid_id("short"));
        let v = json!({"applications": {"gecko": {"id": "a@b.c"}}});
        assert_eq!(gecko_id(&v), Some("a@b.c"));
        assert_eq!(
            derive_id(&v, None, Path::new("/p")),
            id_from_bytes(b"a@b.c")
        );
        assert_eq!(
            derive_id(&json!({}), None, Path::new("/p")),
            id_from_bytes(b"/p")
        );
        assert_eq!(id_from_crx_id(&[0u8; 16]).unwrap(), "a".repeat(32));
        assert_eq!(id_from_crx_id(&[0xffu8; 16]).unwrap(), "p".repeat(32));
    }

    #[test]
    fn permissions_split() {
        let v = json!({"permissions": ["storage", "https://a.test/*", "<all_urls>"], "host_permissions": ["*://b.test/*"]});
        let (p, h) = permissions(&v);
        assert_eq!(p, ["storage"]);
        assert_eq!(h, ["*://b.test/*", "https://a.test/*", "<all_urls>"]);
    }

    #[test]
    fn popups() {
        assert_eq!(
            popup(&json!({"manifest_version": 3, "action": {"default_popup": "/p.html"}})),
            Some("p.html".into())
        );
        assert_eq!(
            popup(&json!({"manifest_version": 2, "page_action": {"default_popup": "q.html"}})),
            Some("q.html".into())
        );
        assert_eq!(
            popup(&json!({"manifest_version": 3, "browser_action": {"default_popup": "q.html"}})),
            None
        );
    }
}
