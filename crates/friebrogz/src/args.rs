//! Command line: `friebrogz [--profile <dir>] [--smoke-test [--smoke-timeout <secs>]] [url-or-path]`,
//! plus the content-process entry (`--content-process <token>`) that Servo's multiprocess mode
//! spawns.

use std::path::PathBuf;
use std::time::Duration;

/// How long `--smoke-test` waits for the page title before failing.
pub const DEFAULT_SMOKE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// Keep all state under this directory instead of the system config/data/cache dirs.
    pub profile: Option<PathBuf>,
    /// First positional argument: a URL, a file path or a search phrase.
    pub open: Option<String>,
    /// `--smoke-test`: run on a fresh temporary profile and exit once the page reports success.
    pub smoke_test: bool,
    /// `--smoke-timeout <secs>`: the smoke test fails after this long.
    pub smoke_timeout: Duration,
}

impl Default for Args {
    fn default() -> Args {
        Args { profile: None, open: None, smoke_test: false, smoke_timeout: DEFAULT_SMOKE_TIMEOUT }
    }
}

/// A positive whole number of seconds; anything else is rejected.
fn parse_timeout(value: &str) -> Option<Duration> {
    value.parse::<u64>().ok().filter(|s| *s > 0).map(Duration::from_secs)
}

/// The token after `--content-process` when this process is a Servo content process.
pub fn content_process_token(argv: &[String]) -> Option<String> {
    let at = argv.iter().position(|a| a == "--content-process")?;
    argv.get(at + 1).cloned()
}

/// Parses everything after `argv[0]`. Unknown flags are ignored.
pub fn parse(argv: &[String]) -> Args {
    let mut args = Args::default();
    let mut it = argv.iter().skip(1);
    while let Some(arg) = it.next() {
        if arg == "--profile" {
            args.profile = it.next().map(PathBuf::from);
        } else if let Some(dir) = arg.strip_prefix("--profile=") {
            args.profile = Some(PathBuf::from(dir));
        } else if arg == "--smoke-test" {
            args.smoke_test = true;
        } else if arg == "--smoke-timeout" {
            if let Some(t) = it.next().and_then(|v| parse_timeout(v)) {
                args.smoke_timeout = t;
            }
        } else if let Some(v) = arg.strip_prefix("--smoke-timeout=") {
            if let Some(t) = parse_timeout(v) {
                args.smoke_timeout = t;
            }
        } else if arg.starts_with('-') && arg.len() > 1 {
            continue;
        } else if args.open.is_none() {
            args.open = Some(arg.clone());
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn profile_and_url_in_any_order() {
        let a = parse(&argv(&["friebrogz", "https://example.com", "--profile", "/tmp/p"]));
        assert_eq!(a.profile, Some(PathBuf::from("/tmp/p")));
        assert_eq!(a.open.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn profile_equals_form_and_unknown_flags() {
        let a = parse(&argv(&["friebrogz", "--weird", "--profile=/x", "rust lang"]));
        assert_eq!(a.profile, Some(PathBuf::from("/x")));
        assert_eq!(a.open.as_deref(), Some("rust lang"));
    }

    #[test]
    fn only_the_first_positional_is_used() {
        let a = parse(&argv(&["friebrogz", "a.example", "b.example"]));
        assert_eq!(a.open.as_deref(), Some("a.example"));
    }

    #[test]
    fn no_arguments() {
        assert_eq!(parse(&argv(&["friebrogz"])), Args::default());
    }

    #[test]
    fn content_process_token_follows_the_flag() {
        assert_eq!(content_process_token(&argv(&["f", "--content-process", "tok"])), Some("tok".into()));
        assert_eq!(content_process_token(&argv(&["f", "--content-process"])), None);
        assert_eq!(content_process_token(&argv(&["f", "--profile", "x"])), None);
    }

    #[test]
    fn smoke_flags() {
        let a = parse(&argv(&["f", "--smoke-test", "--smoke-timeout", "10", "data:text/html,x"]));
        assert!(a.smoke_test);
        assert_eq!(a.smoke_timeout, Duration::from_secs(10));
        assert_eq!(a.open.as_deref(), Some("data:text/html,x"));
        let b = parse(&argv(&["f", "data:,y", "--smoke-timeout=7", "--smoke-test"]));
        assert!(b.smoke_test);
        assert_eq!(b.smoke_timeout, Duration::from_secs(7));
        assert_eq!(b.open.as_deref(), Some("data:,y"));
    }

    #[test]
    fn smoke_defaults_and_bad_timeouts() {
        let a = parse(&argv(&["f"]));
        assert!(!a.smoke_test);
        assert_eq!(a.smoke_timeout, DEFAULT_SMOKE_TIMEOUT);
        for bad in ["0", "abc", "-3"] {
            let a = parse(&argv(&["f", "--smoke-test", "--smoke-timeout", bad]));
            assert_eq!(a.smoke_timeout, DEFAULT_SMOKE_TIMEOUT, "{bad}");
        }
        // The value of --smoke-timeout is not mistaken for the url.
        let a = parse(&argv(&["f", "--smoke-timeout", "5"]));
        assert_eq!(a.open, None);
    }
}
