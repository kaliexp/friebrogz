//! `_locales` message loading and `__MSG_name__` substitution.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

/// One entry of a `messages.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub message: String,
    /// Lowercased placeholder name to content.
    pub placeholders: BTreeMap<String, String>,
}

/// Messages keyed by lowercased name.
pub type Messages = HashMap<String, Message>;

fn parse_messages(text: &str) -> Messages {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
        return Messages::new();
    };
    let mut out = Messages::new();
    for (key, entry) in root {
        let Some(message) = entry.get("message").and_then(Value::as_str) else {
            continue;
        };
        let mut placeholders = BTreeMap::new();
        if let Some(Value::Object(ph)) = entry.get("placeholders") {
            for (name, def) in ph {
                if let Some(content) = def.get("content").and_then(Value::as_str) {
                    placeholders.insert(name.to_ascii_lowercase(), content.to_string());
                }
            }
        }
        out.insert(
            key.to_ascii_lowercase(),
            Message {
                message: message.to_string(),
                placeholders,
            },
        );
    }
    out
}

/// Loads the messages for `lang`, falling back to `default_locale`.
///
/// Chain, lowest to highest priority: `default_locale`, the language part of `lang`, `lang`
/// itself (with `-` read as `_`). Directory names match case-insensitively.
pub fn load_messages(dir: &Path, default_locale: Option<&str>, lang: &str) -> Messages {
    let root = dir.join("_locales");
    let Ok(rd) = fs::read_dir(&root) else {
        return Messages::new();
    };
    let mut dirs: HashMap<String, String> = HashMap::new();
    for e in rd.flatten() {
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
            && let Some(name) = e.file_name().to_str()
        {
            dirs.insert(name.to_ascii_lowercase(), name.to_string());
        }
    }
    let norm = lang.replace('-', "_");
    let base = norm.split('_').next().unwrap_or("").to_string();
    let mut chain: Vec<String> = Vec::new();
    if let Some(d) = default_locale {
        chain.push(d.replace('-', "_"));
    }
    chain.push(base);
    chain.push(norm);
    let mut out = Messages::new();
    let mut seen: Vec<String> = Vec::new();
    for loc in chain {
        let key = loc.to_ascii_lowercase();
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.push(key.clone());
        let Some(actual) = dirs.get(&key) else {
            continue;
        };
        let file = root.join(actual).join("messages.json");
        match fs::read_to_string(&file) {
            Ok(text) => out.extend(parse_messages(&text)),
            Err(e) => log::warn!("cannot read {}: {e}", file.display()),
        }
    }
    out
}

fn expand_placeholder(content: &str, subs: &[String]) -> String {
    let b = content.as_bytes();
    let mut out = String::with_capacity(content.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' && i + 1 < b.len() && (b'1'..=b'9').contains(&b[i + 1]) {
            if let Some(s) = subs.get((b[i + 1] - b'1') as usize) {
                out.push_str(s);
            }
            i += 2;
        } else {
            let ch = content[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Expands one message: `$$` is `$`, `$1`..`$9` are substitutions and `$name$` is a placeholder.
pub fn expand(msg: &Message, subs: &[String]) -> String {
    let s = msg.message.as_str();
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'$' {
            let ch = s[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        match b.get(i + 1) {
            Some(b'$') => {
                out.push('$');
                i += 2;
            }
            Some(d @ b'1'..=b'9') => {
                if let Some(sub) = subs.get((d - b'1') as usize) {
                    out.push_str(sub);
                }
                i += 2;
            }
            _ => {
                let close = s[i + 1..].find('$').map(|j| i + 1 + j);
                if let Some(j) = close
                    && j > i + 1
                    && let Some(content) = msg.placeholders.get(&s[i + 1..j].to_ascii_lowercase())
                {
                    out.push_str(&expand_placeholder(content, subs));
                    i = j + 1;
                } else {
                    out.push('$');
                    i += 1;
                }
            }
        }
    }
    out
}

/// `chrome.i18n.getMessage` without predefined `@@` messages. Unknown names give `None`.
pub fn get_message(msgs: &Messages, name: &str, subs: &[String]) -> Option<String> {
    msgs.get(&name.to_ascii_lowercase())
        .map(|m| expand(m, subs))
}

static MSG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"__MSG_(\w+)__").expect("static regex"));

/// Replaces `__MSG_name__` tokens; unknown names stay untouched.
pub fn substitute(msgs: &Messages, s: &str) -> String {
    if !s.contains("__MSG_") {
        return s.to_string();
    }
    MSG_RE
        .replace_all(s, |c: &regex::Captures| {
            get_message(msgs, &c[1], &[]).unwrap_or_else(|| c[0].to_string())
        })
        .into_owned()
}

/// Messages as the JSON object embedded in generated scripts: `{name: {m, p}}`.
pub fn to_js_value(msgs: &Messages) -> Value {
    let sorted: BTreeMap<&String, &Message> = msgs.iter().collect();
    let mut root = Map::new();
    for (k, m) in sorted {
        root.insert(k.clone(), json!({ "m": m.message, "p": m.placeholders }));
    }
    Value::Object(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msgs(json: &str) -> Messages {
        parse_messages(json)
    }

    #[test]
    fn substitution_and_case_insensitive_keys() {
        let m = msgs(r#"{"Name": {"message": "My Ext"}, "desc": {"message": "Does $1 and $$"}}"#);
        assert_eq!(substitute(&m, "__MSG_name__"), "My Ext");
        assert_eq!(substitute(&m, "x __MSG_NAME__ y"), "x My Ext y");
        assert_eq!(substitute(&m, "__MSG_missing__"), "__MSG_missing__");
        assert_eq!(
            get_message(&m, "desc", &["A".into()]).unwrap(),
            "Does A and $"
        );
    }

    #[test]
    fn placeholders() {
        let m = msgs(
            r#"{"g": {"message": "Hi $USER$, $1!", "placeholders": {"user": {"content": "<$1>"}}}}"#,
        );
        assert_eq!(
            get_message(&m, "g", &["Bob".into()]).unwrap(),
            "Hi <Bob>, Bob!"
        );
        assert_eq!(get_message(&m, "g", &[]).unwrap(), "Hi <>, !");
    }

    #[test]
    fn lone_dollar_is_kept() {
        let m = msgs(r#"{"p": {"message": "cost $5 or $x"}}"#);
        assert_eq!(get_message(&m, "p", &[]).unwrap(), "cost  or $x");
    }
}
