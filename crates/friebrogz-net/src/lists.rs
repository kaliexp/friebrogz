//! Filter list selection and per-site exceptions.

use friebrogz_blocker::DEFAULT_LISTS;
use friebrogz_core::settings::{AdblockSettings, Language};

const RUSSIAN_LIST: &str = "ru-adlist";

/// Whether a built-in list is on: an explicit disable wins, then an explicit enable, then the
/// list's default; the Russian list is also on when the UI language is Russian.
pub fn list_enabled(adb: &AdblockSettings, id: &str, default_enabled: bool, lang: Language) -> bool {
    if adb.disabled_lists.iter().any(|l| l == id) {
        return false;
    }
    default_enabled
        || adb.enabled_lists.iter().any(|l| l == id)
        || (id == RUSSIAN_LIST && lang == Language::Ru)
}

/// `(id, url)` of every list to fetch: enabled built-in lists, then `custom-<n>` for each custom
/// URL (`n` is its index in `custom_list_urls`; blank entries are skipped).
pub fn enabled_lists(adb: &AdblockSettings, lang: Language) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = DEFAULT_LISTS
        .iter()
        .filter(|l| list_enabled(adb, l.id, l.default_enabled, lang))
        .map(|l| (l.id.to_owned(), l.url.to_owned()))
        .collect();
    for (n, url) in adb.custom_list_urls.iter().enumerate() {
        let url = url.trim();
        if !url.is_empty() {
            out.push((format!("custom-{n}"), url.to_owned()));
        }
    }
    out
}

/// `host` equals an exception or is a subdomain of one. Entries are compared case-insensitively;
/// a leading `*.` or `.` on an entry is ignored.
pub fn host_excepted(host: &str, exceptions: &[String]) -> bool {
    let host = host.trim_end_matches('.');
    exceptions.iter().any(|e| {
        let e = e.trim().trim_start_matches("*.").trim_matches('.');
        if e.is_empty() || host.len() < e.len() {
            return false;
        }
        let (head, tail) = host.split_at(host.len() - e.len());
        tail.eq_ignore_ascii_case(e) && (head.is_empty() || head.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[(String, String)]) -> Vec<&str> {
        v.iter().map(|(i, _)| i.as_str()).collect()
    }

    #[test]
    fn exceptions_match_host_and_subdomains() {
        let ex = vec!["Example.com".to_owned(), "*.news.org".to_owned(), "".to_owned()];
        assert!(host_excepted("example.com", &ex));
        assert!(host_excepted("www.example.com", &ex));
        assert!(host_excepted("a.b.example.com", &ex));
        assert!(host_excepted("news.org", &ex));
        assert!(host_excepted("example.com.", &ex));
        assert!(!host_excepted("notexample.com", &ex));
        assert!(!host_excepted("example.com.evil.net", &ex));
        assert!(!host_excepted("com", &ex));
        assert!(!host_excepted("anything.net", &[String::new()]));
    }

    #[test]
    fn defaults_enable_everything_but_ru() {
        let adb = AdblockSettings::default();
        let en = enabled_lists(&adb, Language::En);
        assert!(!ids(&en).contains(&"ru-adlist"));
        assert!(ids(&en).contains(&"easylist"));
        assert_eq!(en.len(), DEFAULT_LISTS.iter().filter(|l| l.default_enabled).count());
    }

    #[test]
    fn russian_ui_enables_ru_list_unless_disabled() {
        let mut adb = AdblockSettings::default();
        assert!(ids(&enabled_lists(&adb, Language::Ru)).contains(&"ru-adlist"));
        adb.disabled_lists.push("ru-adlist".to_owned());
        assert!(!ids(&enabled_lists(&adb, Language::Ru)).contains(&"ru-adlist"));
    }

    #[test]
    fn disabled_and_opt_in_lists() {
        let mut adb = AdblockSettings::default();
        adb.disabled_lists.push("easylist".to_owned());
        adb.enabled_lists.push("ru-adlist".to_owned());
        let lists = enabled_lists(&adb, Language::En);
        assert!(!ids(&lists).contains(&"easylist"));
        assert!(ids(&lists).contains(&"ru-adlist"));
    }

    #[test]
    fn custom_lists_keep_their_index() {
        let adb = AdblockSettings {
            custom_list_urls: vec!["https://a.test/x.txt".into(), "  ".into(), " https://b.test/y.txt ".into()],
            ..AdblockSettings::default()
        };
        let lists = enabled_lists(&adb, Language::En);
        let custom: Vec<_> = lists.iter().filter(|(i, _)| i.starts_with("custom-")).collect();
        assert_eq!(custom.len(), 2);
        assert_eq!(custom[0], &("custom-0".to_owned(), "https://a.test/x.txt".to_owned()));
        assert_eq!(custom[1], &("custom-2".to_owned(), "https://b.test/y.txt".to_owned()));
    }
}
