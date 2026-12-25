mod common;

use std::fs;

use common::*;
use friebrogz_ext::ExtensionManager;
use tempfile::{TempDir, tempdir};
use url::Url;

fn setup(manifest: &str) -> (TempDir, ExtensionManager, String) {
    let t = tempdir().unwrap();
    fs::write(t.path().join("secret.txt"), "top secret").unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "ext",
        &[
            ("manifest.json", manifest),
            ("popup.html", "<html>popup</html>"),
            ("js/a.js", "console.log(1)"),
            ("img/logo.png", "PNG"),
            ("img/deep/x.png", "PNG2"),
            ("data.json", "{}"),
            ("sp ace/f.txt", "sp"),
            ("_locales/en/messages.json", "{}"),
        ],
    );
    (t, m, id)
}

const PLAIN: &str = r#"{"manifest_version":3,"name":"R","version":"1"}"#;

#[test]
fn serves_files_with_mime_types() {
    let (_t, m, id) = setup(PLAIN);
    let (body, mime) = m.resource(&id, "/popup.html", None).unwrap();
    assert_eq!(body, b"<html>popup</html>");
    assert_eq!(mime, "text/html");
    assert_eq!(
        m.resource(&id, "js/a.js", None).unwrap().1,
        "text/javascript"
    );
    assert_eq!(
        m.resource(&id, "/img/logo.png", None).unwrap().1,
        "image/png"
    );
    assert_eq!(
        m.resource(&id, "/data.json", None).unwrap().1,
        "application/json"
    );
    assert_eq!(
        m.resource(&id, "/js/a.js?x=1#y", None).unwrap().0,
        b"console.log(1)"
    );
    // Percent-encoded names decode to the real file.
    assert_eq!(m.resource(&id, "/sp%20ace/f.txt", None).unwrap().0, b"sp");
    assert_eq!(
        m.resource(&id, "/js%2Fa.js", None).unwrap().0,
        b"console.log(1)"
    );
    // `.` and empty segments are harmless.
    assert!(m.resource(&id, "/js/./a.js", None).is_some());
    assert!(m.resource(&id, "/js//a.js", None).is_some());
}

#[test]
fn missing_and_directory_requests_give_none() {
    let (_t, m, id) = setup(PLAIN);
    assert!(m.resource(&id, "/nope.html", None).is_none());
    assert!(m.resource(&id, "/js", None).is_none());
    assert!(m.resource(&id, "/", None).is_none());
    assert!(m.resource(&id, "", None).is_none());
    assert!(
        m.resource("p".repeat(32).as_str(), "/popup.html", None)
            .is_none()
    );
}

#[test]
fn path_traversal_is_refused() {
    let (t, m, id) = setup(PLAIN);
    // The target really exists next to the extension directory.
    assert!(t.path().join("secret.txt").is_file());
    let secret_rel = "src/../secret.txt";
    assert!(t.path().join(secret_rel).is_file());
    for p in [
        "../secret.txt",
        "/../secret.txt",
        "../../secret.txt",
        "js/../../secret.txt",
        "js/../a.js",
        "%2e%2e/secret.txt",
        "/%2e%2e/secret.txt",
        "%2E%2E%2Fsecret.txt",
        "..%2fsecret.txt",
        "js/%2e%2e/%2e%2e/secret.txt",
        "..\\secret.txt",
        "..%5csecret.txt",
        "js\\a.js",
        "js%5Ca.js",
        "/etc/passwd",
        "//etc/passwd",
        "///etc/passwd",
        "C:/Windows/win.ini",
        "C:\\Windows\\win.ini",
        "/js/a.js%00.png",
        "js/a.js\0",
        "%00",
    ] {
        assert!(m.resource(&id, p, None).is_none(), "{p:?} must be refused");
    }
    // Sanity: the same files are served by clean paths.
    assert!(m.resource(&id, "js/a.js", None).is_some());
}

#[cfg(unix)]
#[test]
fn symlink_escaping_the_extension_dir_is_refused() {
    use std::os::unix::fs::symlink;
    let (t, m, id) = setup(PLAIN);
    let dir = t.path().join("src/ext");
    symlink(t.path().join("secret.txt"), dir.join("link.txt")).unwrap();
    symlink(t.path(), dir.join("up")).unwrap();
    symlink(dir.join("popup.html"), dir.join("inside.html")).unwrap();
    assert!(m.resource(&id, "/link.txt", None).is_none());
    assert!(m.resource(&id, "/up/secret.txt", None).is_none());
    assert_eq!(
        m.resource(&id, "/inside.html", None).unwrap().0,
        b"<html>popup</html>"
    );
}

#[test]
fn disabled_extension_serves_nothing() {
    let (_t, mut m, id) = setup(PLAIN);
    m.set_enabled(&id, false).unwrap();
    assert!(m.resource(&id, "/popup.html", None).is_none());
    m.set_enabled(&id, true).unwrap();
    assert!(m.resource(&id, "/popup.html", None).is_some());
}

fn u(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn same_extension_initiator_reads_everything_others_need_war() {
    let (_t, m, id) = setup(PLAIN);
    let own = u(&format!("chrome-extension://{id}/popup.html"));
    assert!(m.resource(&id, "/js/a.js", Some(&own)).is_some());
    assert!(m.resource(&id, "/data.json", None).is_some());
    let web = u("https://web.test/page");
    assert!(
        m.resource(&id, "/img/logo.png", Some(&web)).is_none(),
        "no web_accessible_resources"
    );
    let other = u(&format!("chrome-extension://{}/x.html", "q".repeat(32)));
    assert!(m.resource(&id, "/img/logo.png", Some(&other)).is_none());
}

#[test]
fn mv2_web_accessible_resources_are_open_to_web_pages() {
    let (_t, m, id) = setup(
        r#"{"manifest_version":2,"name":"R","version":"1","web_accessible_resources":["img/*.png","/data.json"]}"#,
    );
    let web = u("https://web.test/page");
    assert!(m.resource(&id, "/img/logo.png", Some(&web)).is_some());
    assert!(
        m.resource(&id, "/img/deep/x.png", Some(&web)).is_some(),
        "* crosses directories"
    );
    assert!(m.resource(&id, "/data.json", Some(&web)).is_some());
    assert!(m.resource(&id, "/popup.html", Some(&web)).is_none());
    assert!(m.resource(&id, "/js/a.js", Some(&web)).is_none());
    assert!(
        m.resource(&id, "/_locales/en/messages.json", Some(&web))
            .is_none()
    );
    // Traversal cannot smuggle a protected file past the glob.
    assert!(m.resource(&id, "/img/../popup.html", Some(&web)).is_none());
    assert!(
        m.resource(&id, "/img/%2e%2e/popup.html", Some(&web))
            .is_none()
    );
}

#[test]
fn mv3_web_accessible_resources_check_the_initiator_origin() {
    let (_t, m, id) = setup(
        r#"{"manifest_version":3,"name":"R","version":"1","web_accessible_resources":[
            {"resources":["img/logo.png"],"matches":["https://allowed.test/*","*://*.wild.test/*"]},
            {"resources":["data.json"],"extension_ids":["abcdefghijklmnopabcdefghijklmnop"]},
            {"resources":["popup.html"]}
        ]}"#,
    );
    let ok = u("https://allowed.test/some/page?q=1");
    assert!(m.resource(&id, "/img/logo.png", Some(&ok)).is_some());
    assert!(
        m.resource(&id, "/img/logo.png", Some(&u("http://sub.wild.test/x")))
            .is_some()
    );
    assert!(
        m.resource(&id, "/img/logo.png", Some(&u("https://denied.test/")))
            .is_none()
    );
    assert!(
        m.resource(&id, "/img/logo.png", Some(&u("http://allowed.test/")))
            .is_none(),
        "scheme must match"
    );
    assert!(
        m.resource(&id, "/img/deep/x.png", Some(&ok)).is_none(),
        "only listed resources"
    );
    assert!(
        m.resource(&id, "/data.json", Some(&ok)).is_none(),
        "extension_ids entry is not for web pages"
    );
    let friend = u("chrome-extension://abcdefghijklmnopabcdefghijklmnop/p.html");
    assert!(m.resource(&id, "/data.json", Some(&friend)).is_some());
    let stranger = u("chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba/p.html");
    assert!(m.resource(&id, "/data.json", Some(&stranger)).is_none());
    assert!(
        m.resource(&id, "/popup.html", Some(&ok)).is_none(),
        "entry without matches is private"
    );
    // A browser-initiated load (no initiator) is not restricted.
    assert!(m.resource(&id, "/popup.html", None).is_some());
}
