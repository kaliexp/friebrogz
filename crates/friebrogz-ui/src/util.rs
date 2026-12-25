//! Pure helpers with no egui state; unit tested.

use friebrogz_core::settings::{AdblockSettings, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN};

/// What a tab row shows: the title, else the URL host, else `None` (the caller shows "New tab").
pub fn tab_title<'a>(title: &'a str, url: &'a str) -> Option<&'a str> {
    let title = title.trim();
    if !title.is_empty() {
        return Some(title);
    }
    let (host, _) = split_url(url);
    if host.is_empty() { None } else { Some(host) }
}

/// Bytes as "312 MB" / "1.4 GB" (binary units, one decimal from 1 GB).
pub fn format_bytes(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

/// Splits a URL for display into `(host, rest)` with the scheme and a leading `www.` removed.
/// `rest` starts at the first `/`, `?` or `#` (empty when there is none). Strings without a
/// scheme are split the same way; a URL without a host returns the whole text as `rest`.
pub fn split_url(url: &str) -> (&str, &str) {
    let without_scheme = match url.split_once("://") {
        Some((scheme, tail)) if !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.') => tail,
        _ => url,
    };
    let without_www = without_scheme.strip_prefix("www.").unwrap_or(without_scheme);
    let end = without_www.find(['/', '?', '#']).unwrap_or(without_www.len());
    let (authority, rest) = without_www.split_at(end);
    // Drop userinfo; keep the port with the host.
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    (host, rest)
}

/// A list is on unless it is in `disabled_lists`; a list that is off by default is on only when
/// it is in `enabled_lists`.
pub fn list_enabled(adblock: &AdblockSettings, id: &str, default_enabled: bool) -> bool {
    if default_enabled {
        !adblock.disabled_lists.iter().any(|l| l == id)
    } else {
        adblock.enabled_lists.iter().any(|l| l == id)
    }
}

/// Stores the on/off state of a list so that `list_enabled` returns `on`, keeping both vectors
/// free of redundant entries.
pub fn set_list_enabled(adblock: &mut AdblockSettings, id: &str, default_enabled: bool, on: bool) {
    adblock.disabled_lists.retain(|l| l != id);
    adblock.enabled_lists.retain(|l| l != id);
    if on != default_enabled {
        let target = if on { &mut adblock.enabled_lists } else { &mut adblock.disabled_lists };
        target.push(id.to_owned());
    }
}

pub fn clamp_sidebar(width: f32) -> f32 {
    if width.is_nan() { SIDEBAR_WIDTH_MIN } else { width.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX) }
}

/// "5 min ago" style ages in whole units; the caller supplies the unit words.
pub fn age_parts(secs: u64) -> (u64, AgeUnit) {
    match secs {
        0..=59 => (secs, AgeUnit::Second),
        60..=3599 => (secs / 60, AgeUnit::Minute),
        3600..=86_399 => (secs / 3600, AgeUnit::Hour),
        _ => (secs / 86_400, AgeUnit::Day),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgeUnit {
    Second,
    Minute,
    Hour,
    Day,
}

/// First letter of a workspace name, uppercased, for icon-less workspaces.
pub fn initial(name: &str) -> String {
    name.trim().chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_falls_back_to_host_then_none() {
        assert_eq!(tab_title("  Rust  ", "https://rust-lang.org/"), Some("Rust"));
        assert_eq!(tab_title("", "https://www.rust-lang.org/learn"), Some("rust-lang.org"));
        assert_eq!(tab_title("", ""), None);
        assert_eq!(tab_title("   ", ""), None);
    }

    #[test]
    fn bytes_format() {
        assert_eq!(format_bytes(0), "0 KB");
        assert_eq!(format_bytes(312 * 1024 * 1024 + 5), "312 MB");
        assert_eq!(format_bytes(1536 * 1024 * 1024), "1.5 GB");
        assert_eq!(format_bytes(900 * 1024), "900 KB");
    }

    #[test]
    fn url_split() {
        assert_eq!(split_url("https://www.example.com/a/b?q=1#x"), ("example.com", "/a/b?q=1#x"));
        assert_eq!(split_url("http://localhost:8080"), ("localhost:8080", ""));
        assert_eq!(split_url("https://user:pw@host.org/p"), ("host.org", "/p"));
        assert_eq!(split_url("example.com?x=1"), ("example.com", "?x=1"));
        assert_eq!(split_url("about:blank"), ("about:blank", ""));
        assert_eq!(split_url(""), ("", ""));
    }

    #[test]
    fn list_rule() {
        let mut a = AdblockSettings::default();
        assert!(list_enabled(&a, "easylist", true));
        assert!(!list_enabled(&a, "annoyances", false));
        a.disabled_lists.push("easylist".into());
        a.enabled_lists.push("annoyances".into());
        assert!(!list_enabled(&a, "easylist", true));
        assert!(list_enabled(&a, "annoyances", false));
    }

    #[test]
    fn list_toggle_round_trips_without_leftovers() {
        let mut a = AdblockSettings::default();
        set_list_enabled(&mut a, "easylist", true, false);
        assert_eq!(a.disabled_lists, ["easylist"]);
        assert!(!list_enabled(&a, "easylist", true));
        set_list_enabled(&mut a, "easylist", true, true);
        assert!(a.disabled_lists.is_empty() && a.enabled_lists.is_empty());
        set_list_enabled(&mut a, "annoyances", false, true);
        assert_eq!(a.enabled_lists, ["annoyances"]);
        set_list_enabled(&mut a, "annoyances", false, false);
        assert!(a.enabled_lists.is_empty() && a.disabled_lists.is_empty());
    }

    #[test]
    fn sidebar_clamp() {
        assert_eq!(clamp_sidebar(100.0), 180.0);
        assert_eq!(clamp_sidebar(500.0), 420.0);
        assert_eq!(clamp_sidebar(250.0), 250.0);
        assert_eq!(clamp_sidebar(f32::NAN), 180.0);
    }

    #[test]
    fn age_units() {
        assert_eq!(age_parts(5), (5, AgeUnit::Second));
        assert_eq!(age_parts(125), (2, AgeUnit::Minute));
        assert_eq!(age_parts(7200), (2, AgeUnit::Hour));
        assert_eq!(age_parts(200_000), (2, AgeUnit::Day));
    }

    #[test]
    fn initial_letter() {
        assert_eq!(initial("work"), "W");
        assert_eq!(initial("  "), "?");
        assert_eq!(initial("ёлка"), "Ё");
    }
}
