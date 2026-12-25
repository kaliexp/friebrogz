//! Match patterns and globs compiled to regex sources.
//!
//! The same source string is used by the Rust `regex` crate and by JavaScript `RegExp` in the
//! generated scripts, so only constructs common to both are emitted: `(?:...)`, `[^...]`,
//! `[\s\S]`, `[0-9]` and a small escape set. There are no inline flags: scheme and host are
//! lowercased when the pattern is compiled (URLs are already lowercase there) and paths are
//! case-sensitive.

use regex::Regex;

const SPECIAL: &str = "\\^$.|?*+()[]{}";
const ANY: &str = r"[\s\S]*";

fn push_escaped(out: &mut String, c: char) {
    if SPECIAL.contains(c) {
        out.push('\\');
    }
    out.push(c);
}

/// Escapes `s` so it matches literally in both regex dialects.
pub fn escape_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        push_escaped(&mut out, c);
    }
    out
}

fn split_host_port(hostport: &str) -> (&str, Option<&str>) {
    if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(i) => (&hostport[..=i], hostport[i + 1..].strip_prefix(':')),
            None => (hostport, None),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    }
}

/// Compiles an extension match pattern to an anchored regex source.
///
/// The regex is meant to be tested against a URL without its fragment.
pub fn compile_match_pattern(pattern: &str) -> Result<String, String> {
    let p = pattern.trim();
    if p == "<all_urls>" {
        return Ok(format!(r"^(?:https?|wss?|ftp|file)://{ANY}$"));
    }
    let (scheme, rest) = p
        .split_once("://")
        .ok_or_else(|| format!("invalid match pattern: {p}"))?;
    let scheme = scheme.to_ascii_lowercase();
    let scheme_re = if scheme == "*" {
        "https?".to_string()
    } else if !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    {
        escape_literal(&scheme)
    } else {
        return Err(format!("invalid scheme in match pattern: {p}"));
    };
    let slash = rest
        .find('/')
        .ok_or_else(|| format!("match pattern has no path: {p}"))?;
    let (hostport, path) = rest.split_at(slash);
    let (host, port) = split_host_port(hostport);
    if let Some(port) = port
        && port != "*"
        && (port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(format!("invalid port in match pattern: {p}"));
    }
    let host = host.to_ascii_lowercase();
    let host_re = if host.is_empty() {
        if scheme != "file" {
            return Err(format!("match pattern has no host: {p}"));
        }
        String::new()
    } else if host == "*" {
        "[^/?#@]*".to_string()
    } else if let Some(domain) = host.strip_prefix("*.") {
        if domain.is_empty() || domain.contains('*') {
            return Err(format!("invalid host in match pattern: {p}"));
        }
        format!(r"(?:[^/?#@:]*\.)?{}", escape_literal(domain))
    } else if host.contains('*') {
        return Err(format!("invalid host in match pattern: {p}"));
    } else {
        escape_literal(&host)
    };
    let port_re = if host == "*" {
        String::new()
    } else {
        match port {
            None | Some("*") => "(?::[0-9]+)?".to_string(),
            Some(digits) => {
                let is_default = matches!(
                    (scheme.as_str(), digits),
                    ("http" | "ws", "80") | ("https" | "wss", "443") | ("ftp", "21")
                ) || (scheme == "*" && matches!(digits, "80" | "443"));
                if is_default {
                    format!("(?::{digits})?")
                } else {
                    format!(":{digits}")
                }
            }
        }
    };
    let mut path_re = String::with_capacity(path.len() + 8);
    for c in path.chars() {
        if c == '*' {
            path_re.push_str(ANY);
        } else {
            push_escaped(&mut path_re, c);
        }
    }
    Ok(format!("^{scheme_re}://{host_re}{port_re}{path_re}$"))
}

/// Compiles a Greasemonkey-style glob (`*` any run, `?` any single character).
pub fn compile_glob(glob: &str) -> String {
    let mut out = String::with_capacity(glob.len() + 8);
    out.push('^');
    for c in glob.chars() {
        match c {
            '*' => out.push_str(ANY),
            '?' => out.push_str(r"[\s\S]"),
            c => push_escaped(&mut out, c),
        }
    }
    out.push('$');
    out
}

/// Compiles a resource path glob where only `*` is special (web_accessible_resources).
pub fn compile_path_glob(glob: &str) -> String {
    let mut out = String::with_capacity(glob.len() + 8);
    out.push('^');
    for c in glob.trim_start_matches('/').chars() {
        if c == '*' {
            out.push_str(ANY);
        } else {
            push_escaped(&mut out, c);
        }
    }
    out.push('$');
    out
}

/// Returns `url` without its fragment.
pub fn strip_fragment(url: &str) -> &str {
    match url.find('#') {
        Some(i) => &url[..i],
        None => url,
    }
}

/// A set of compiled regexes that keeps the sources for embedding in JavaScript.
#[derive(Clone, Debug, Default)]
pub struct UrlSet {
    sources: Vec<String>,
    regexes: Vec<Regex>,
}

impl UrlSet {
    fn push_source(&mut self, source: String) {
        match Regex::new(&source) {
            Ok(re) => {
                self.sources.push(source);
                self.regexes.push(re);
            }
            Err(e) => log::warn!("dropping uncompilable pattern {source:?}: {e}"),
        }
    }

    /// Compiles match patterns; invalid ones are logged and dropped.
    pub fn from_patterns<S: AsRef<str>>(patterns: &[S]) -> UrlSet {
        let mut set = UrlSet::default();
        for p in patterns {
            match compile_match_pattern(p.as_ref()) {
                Ok(src) => set.push_source(src),
                Err(e) => log::warn!("{e}"),
            }
        }
        set
    }

    /// Compiles globs.
    pub fn from_globs<S: AsRef<str>>(globs: &[S]) -> UrlSet {
        let mut set = UrlSet::default();
        for g in globs {
            set.push_source(compile_glob(g.as_ref()));
        }
        set
    }

    /// Compiles resource path globs.
    pub fn from_path_globs<S: AsRef<str>>(globs: &[S]) -> UrlSet {
        let mut set = UrlSet::default();
        for g in globs {
            set.push_source(compile_path_glob(g.as_ref()));
        }
        set
    }

    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    pub fn is_empty(&self) -> bool {
        self.regexes.is_empty()
    }

    /// True when any regex matches `s` as given.
    pub fn any(&self, s: &str) -> bool {
        self.regexes.iter().any(|r| r.is_match(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pattern: &str, url: &str) -> bool {
        let re = Regex::new(&compile_match_pattern(pattern).unwrap()).unwrap();
        re.is_match(strip_fragment(url))
    }

    #[test]
    fn host_wildcard_matches_bare_and_subdomains() {
        let p = "*://*.example.com/*";
        assert!(m(p, "https://example.com/"));
        assert!(m(p, "http://sub.example.com/a?b=1"));
        assert!(m(p, "https://a.b.example.com:8443/x"));
        assert!(!m(p, "https://example.org/"));
        assert!(!m(p, "https://notexample.com/"));
        assert!(!m(p, "ftp://example.com/"));
        assert!(!m(p, "https://example.com.evil.org/"));
    }

    #[test]
    fn schemes_and_all_urls() {
        assert!(m("<all_urls>", "https://a.test/x"));
        assert!(m("<all_urls>", "file:///tmp/a.html"));
        assert!(!m("<all_urls>", "chrome-extension://abc/x.html"));
        assert!(m("https://a.test/*", "https://a.test/"));
        assert!(!m("https://a.test/*", "http://a.test/"));
        assert!(m("*://a.test/*", "http://a.test/"));
        assert!(!m("*://a.test/*", "ftp://a.test/"));
        assert!(m("file:///*", "file:///tmp/a.html"));
        assert!(m("ftp://a.test/*", "ftp://a.test/f"));
    }

    #[test]
    fn star_host_and_paths() {
        assert!(m("http://*/*", "http://anything.test:81/p"));
        assert!(m("https://a.test/foo*bar", "https://a.test/fooXYbar"));
        assert!(!m("https://a.test/foo*bar", "https://a.test/foobaz"));
        assert!(m("https://a.test/a?b", "https://a.test/a?b"));
        assert!(!m("https://a.test/a?b", "https://a.test/aab"));
        assert!(m("https://a.test/x", "https://a.test/x#frag"));
        assert!(!m("https://a.test/x", "https://a.test/xy"));
    }

    #[test]
    fn ports() {
        assert!(m("http://localhost/*", "http://localhost:3000/p"));
        assert!(m("http://localhost:3000/*", "http://localhost:3000/p"));
        assert!(!m("http://localhost:3000/*", "http://localhost:3001/p"));
        assert!(m("https://a.test:443/*", "https://a.test/p"));
        assert!(m("http://[::1]/*", "http://[::1]:8080/p"));
    }

    #[test]
    fn invalid_patterns() {
        for bad in [
            "",
            "example.com",
            "http://a.test",
            "http://*a.test/*",
            "http:///x",
            "http://a.test:x/*",
            "ht tp://a/*",
        ] {
            assert!(compile_match_pattern(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn globs_and_path_globs() {
        let g = Regex::new(&compile_glob("https://a.test/*/item?.html")).unwrap();
        assert!(g.is_match("https://a.test/x/y/item1.html"));
        assert!(!g.is_match("https://a.test/item1.html"));
        let w = Regex::new(&compile_path_glob("/img/*.png")).unwrap();
        assert!(w.is_match("img/a/b.png"));
        assert!(!w.is_match("img/a.jpg"));
        assert!(w.is_match("img/a?.png")); // `?` is literal here, so this is just a name
    }

    #[test]
    fn sources_are_js_safe() {
        for p in ["<all_urls>", "*://*.example.com/*", "http://[::1]:80/a+b*"] {
            let s = compile_match_pattern(p).unwrap();
            assert!(!s.contains("(?i"), "{s}");
            assert!(!s.contains("\\-") && !s.contains("\\#"), "{s}");
        }
    }
}
