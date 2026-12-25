//! Command line: `friebrogz [--profile <dir>] [url-or-path]`, plus the content-process entry
//! (`--content-process <token>`) that Servo's multiprocess mode spawns.

use std::path::PathBuf;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// Keep all state under this directory instead of the system config/data/cache dirs.
    pub profile: Option<PathBuf>,
    /// First positional argument: a URL, a file path or a search phrase.
    pub open: Option<String>,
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
}
