//! Turns address bar text into a URL: explicit URL, host-like input, or a web search.

use std::net::{Ipv4Addr, Ipv6Addr};

use url::Url;

const EXPLICIT_PREFIXES: &[&str] =
    &["http://", "https://", "file:", "about:", "data:", "chrome-extension:"];

#[derive(PartialEq, Eq)]
enum Kind {
    /// localhost, IPv4 or IPv6 literal
    Local,
    /// Domain name with a dot
    Domain,
    Search,
}

pub fn resolve(input: &str, search_template: &str) -> Option<Url> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if EXPLICIT_PREFIXES.iter().any(|p| lower.starts_with(p))
        && let Ok(url) = Url::parse(s)
    {
        return Some(url);
    }
    match classify(s) {
        Kind::Local => Url::parse(&format!("http://{s}")).ok(),
        Kind::Domain => Url::parse(&format!("https://{s}")).ok(),
        Kind::Search => Url::parse(&search_template.replace("{query}", &percent_encode(s))).ok(),
    }
}

fn classify(s: &str) -> Kind {
    if s.chars().any(char::is_whitespace) {
        return Kind::Search;
    }
    let authority_end = s.find(['/', '?', '#']).unwrap_or(s.len());
    let authority = &s[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Kind::Search;
    }

    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else { return Kind::Search };
        if addr.parse::<Ipv6Addr>().is_err() || !valid_port_suffix(after) {
            return Kind::Search;
        }
        return Kind::Local;
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => {
                if port.is_empty() || port.parse::<u16>().is_err() || host.contains(':') {
                    return Kind::Search;
                }
                host
            }
            None => authority,
        }
    };

    if host.eq_ignore_ascii_case("localhost") || host.parse::<Ipv4Addr>().is_ok() {
        return Kind::Local;
    }

    let trimmed = host.strip_suffix('.').unwrap_or(host);
    if !trimmed.contains('.') || trimmed.split('.').any(str::is_empty) {
        return Kind::Search;
    }
    let tld = trimmed.rsplit('.').next().unwrap_or("");
    if tld.chars().all(|c| c.is_ascii_digit()) {
        return Kind::Search;
    }
    match Url::parse(&format!("https://{authority}")) {
        Ok(u) if matches!(u.host(), Some(url::Host::Domain(_))) => Kind::Domain,
        _ => Kind::Search,
    }
}

/// `""` or `":<port>"`.
fn valid_port_suffix(after: &str) -> bool {
    match after.strip_prefix(':') {
        None => after.is_empty(),
        Some(port) => !port.is_empty() && port.parse::<u16>().is_ok(),
    }
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DDG: &str = "https://duckduckgo.com/?q={query}";

    fn r(input: &str) -> String {
        resolve(input, DDG).unwrap().to_string()
    }

    #[test]
    fn domains_get_https() {
        assert_eq!(r("example.com"), "https://example.com/");
        assert_eq!(r("example.com/path?q=1"), "https://example.com/path?q=1");
        assert_eq!(r("sub.example.co.uk:8443/x"), "https://sub.example.co.uk:8443/x");
    }

    #[test]
    fn idn_gets_https() {
        let u = resolve("пример.рф", DDG).unwrap();
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.host_str(), Some("xn--e1afmkfd.xn--p1ai"));
    }

    #[test]
    fn local_hosts_get_http() {
        assert_eq!(r("localhost:3000"), "http://localhost:3000/");
        assert_eq!(r("localhost"), "http://localhost/");
        assert_eq!(r("192.168.1.1"), "http://192.168.1.1/");
        assert_eq!(r("192.168.1.1:8080/a"), "http://192.168.1.1:8080/a");
        assert_eq!(r("[::1]:8080"), "http://[::1]:8080/");
        assert_eq!(r("[::1]"), "http://[::1]/");
    }

    #[test]
    fn explicit_schemes_pass_through() {
        assert_eq!(r("about:blank"), "about:blank");
        assert_eq!(r("file:///tmp/x"), "file:///tmp/x");
        assert_eq!(r("https://a.b"), "https://a.b/");
        assert_eq!(r("HTTP://Example.com/A"), "http://example.com/A");
        assert_eq!(r("data:text/plain,hi"), "data:text/plain,hi");
        assert_eq!(r("chrome-extension://abcdef/popup.html"), "chrome-extension://abcdef/popup.html");
    }

    #[test]
    fn everything_else_searches() {
        assert_eq!(r("hello world"), "https://duckduckgo.com/?q=hello%20world");
        assert_eq!(r("foo"), "https://duckduckgo.com/?q=foo");
        assert_eq!(r("1.2"), "https://duckduckgo.com/?q=1.2");
        assert_eq!(r("what is rust?"), "https://duckduckgo.com/?q=what%20is%20rust%3F");
        assert_eq!(r("a@b.com"), "https://duckduckgo.com/?q=a%40b.com");
        assert_eq!(r("host.:"), "https://duckduckgo.com/?q=host.%3A");
        assert_eq!(r("a..b"), "https://duckduckgo.com/?q=a..b");
    }

    #[test]
    fn query_is_percent_encoded() {
        let u = resolve("a&b c", DDG).unwrap();
        assert_eq!(u.as_str(), "https://duckduckgo.com/?q=a%26b%20c");
        assert_eq!(u.query_pairs().next().unwrap().1, "a&b c");
        let ru = resolve("привет мир", "https://yandex.ru/search/?text={query}").unwrap();
        assert_eq!(
            ru.as_str(),
            "https://yandex.ru/search/?text=%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82%20%D0%BC%D0%B8%D1%80"
        );
    }

    #[test]
    fn whitespace_trimmed_and_empty_is_none() {
        assert_eq!(r("  example.com \n"), "https://example.com/");
        assert_eq!(r("\t foo bar  "), "https://duckduckgo.com/?q=foo%20bar");
        assert!(resolve("", DDG).is_none());
        assert!(resolve("  \t\n", DDG).is_none());
    }
}
