mod common;

use std::fs;
use std::io::{Cursor, Write};

use common::*;
use friebrogz_ext::{ExtError, ExtensionManager};
use tempfile::tempdir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn mv(version: u8, name: &str, extra: &str) -> String {
    format!(r#"{{"manifest_version":{version},"name":"{name}","version":"1.0"{extra}}}"#)
}

fn ext_files(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, Vec<u8>)> {
    let mut v: Vec<(&'static str, Vec<u8>)> = vec![("manifest.json", MV3.as_bytes().to_vec())];
    v.extend(extra.iter().map(|(n, c)| (*n, c.as_bytes().to_vec())));
    v
}

fn zip_of(files: &[(&'static str, Vec<u8>)]) -> Vec<u8> {
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (*n, c.as_slice())).collect();
    zip_bytes(&refs)
}

#[test]
fn crx3_installs_with_header_id() {
    let t = tempdir().unwrap();
    let key = b"fake-public-key";
    let zip = zip_of(&ext_files(&[("bg/a.js", "1")]));
    let path = t.path().join("a.crx");
    fs::write(&path, crx3(&zip, Some(&first16(key)), None)).unwrap();

    let mut m = manager(t.path());
    let id = m.install_file(&path).unwrap();
    assert_eq!(id, id_of(key));
    assert_eq!(id.len(), 32);
    assert!(
        t.path()
            .join("extensions")
            .join(&id)
            .join("bg/a.js")
            .is_file()
    );
    assert_eq!(m.list().len(), 1);
    let e = m.get(&id).unwrap();
    assert!(e.enabled);
    assert_eq!(
        (e.name.as_str(), e.version.as_str(), e.manifest_version),
        ("T", "1.0", 3)
    );

    // A fresh manager finds the installed extension again.
    let m2 = manager(t.path());
    assert_eq!(m2.list().len(), 1);
    assert_eq!(m2.list()[0].id, id);
}

#[test]
fn crx3_without_signed_data_falls_back_to_proof_key() {
    let t = tempdir().unwrap();
    let key = b"another-key";
    let zip = zip_of(&ext_files(&[]));
    let path = t.path().join("b.crx");
    fs::write(&path, crx3(&zip, None, Some(key))).unwrap();
    let mut m = manager(t.path());
    assert_eq!(m.install_file(&path).unwrap(), id_of(key));
}

#[test]
fn crx2_id_is_sha256_of_key() {
    let t = tempdir().unwrap();
    let key = b"crx2-key-bytes-0123456789";
    let zip = zip_of(&ext_files(&[]));
    let path = t.path().join("c.crx");
    fs::write(&path, crx2(&zip, key, b"sig-sig")).unwrap();
    let mut m = manager(t.path());
    assert_eq!(m.install_file(&path).unwrap(), id_of(key));
}

#[test]
fn malformed_crx_is_rejected() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let zip = zip_of(&ext_files(&[]));
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("trunc.crx", b"Cr24\x03\x00".to_vec()),
        ("ver9.crx", {
            let mut v = b"Cr24".to_vec();
            v.extend(9u32.to_le_bytes());
            v.extend([0; 8]);
            v
        }),
        ("hdr-too-long.crx", {
            let mut v = b"Cr24".to_vec();
            v.extend(3u32.to_le_bytes());
            v.extend(1_000_000u32.to_le_bytes());
            v.extend_from_slice(&zip);
            v
        }),
        ("crx2-empty-key.crx", crx2(&zip, b"", b"s")),
        ("junk.crx", b"hello world".to_vec()),
    ];
    for (name, bytes) in cases {
        let p = t.path().join(name);
        fs::write(&p, bytes).unwrap();
        assert!(
            matches!(m.install_file(&p), Err(ExtError::BadPackage(_))),
            "{name}"
        );
    }
    assert!(m.list().is_empty());
}

#[test]
fn xpi_uses_gecko_id_and_zip_uses_path() {
    let t = tempdir().unwrap();
    let manifest = mv(
        2,
        "Fox",
        r#","browser_specific_settings":{"gecko":{"id":"tool@example.org"}}"#,
    );
    let zip = zip_bytes(&[("manifest.json", manifest.as_bytes())]);
    let xpi = t.path().join("fox.xpi");
    fs::write(&xpi, &zip).unwrap();
    let mut m = manager(t.path());
    assert_eq!(m.install_file(&xpi).unwrap(), id_of(b"tool@example.org"));

    // `applications.gecko.id` (older spelling).
    let manifest = mv(
        2,
        "Old",
        r#","applications":{"gecko":{"id":"old@example.org"}}"#,
    );
    let xpi2 = t.path().join("old.xpi");
    fs::write(&xpi2, zip_bytes(&[("manifest.json", manifest.as_bytes())])).unwrap();
    assert_eq!(m.install_file(&xpi2).unwrap(), id_of(b"old@example.org"));

    // No key, no gecko id: SHA-256 of the canonical package path, stable across reinstalls.
    let plain = t.path().join("plain.zip");
    fs::write(&plain, zip_of(&ext_files(&[]))).unwrap();
    let id = m.install_file(&plain).unwrap();
    assert_eq!(
        id,
        id_of(plain.canonicalize().unwrap().to_string_lossy().as_bytes())
    );
    assert_eq!(m.install_file(&plain).unwrap(), id);
    assert_eq!(m.list().len(), 3);
}

#[test]
fn manifest_key_determines_id() {
    let t = tempdir().unwrap();
    // base64("0123456789abcdef")
    let manifest = mv(3, "Keyed", r#","key":"MDEyMzQ1Njc4OWFiY2RlZg==""#);
    let zip = zip_bytes(&[("manifest.json", manifest.as_bytes())]);
    let p = t.path().join("k.zip");
    fs::write(&p, zip).unwrap();
    let mut m = manager(t.path());
    assert_eq!(m.install_file(&p).unwrap(), id_of(b"0123456789abcdef"));
}

#[test]
fn reinstall_replaces_files_and_keeps_enabled_flag() {
    let t = tempdir().unwrap();
    let key = b"stable-key";
    let mut m = manager(t.path());
    let v1 = zip_bytes(&[
        ("manifest.json", mv(3, "One", "").as_bytes()),
        ("old.js", b"old"),
    ]);
    let p = t.path().join("x.crx");
    fs::write(&p, crx3(&v1, Some(&first16(key)), None)).unwrap();
    let id = m.install_file(&p).unwrap();
    m.set_enabled(&id, false).unwrap();

    let v2 = zip_bytes(&[
        (
            "manifest.json",
            mv(3, "Two", "").replace("1.0", "2.0").as_bytes(),
        ),
        ("new.js", b"new"),
    ]);
    fs::write(&p, crx3(&v2, Some(&first16(key)), None)).unwrap();
    assert_eq!(m.install_file(&p).unwrap(), id);

    assert_eq!(m.list().len(), 1);
    let e = m.get(&id).unwrap();
    assert_eq!((e.name.as_str(), e.version.as_str()), ("Two", "2.0"));
    assert!(!e.enabled, "enabled flag survives reinstall");
    let dir = t.path().join("extensions").join(&id);
    assert!(dir.join("new.js").is_file());
    assert!(!dir.join("old.js").exists(), "old files are gone");
    let leftovers: Vec<_> = fs::read_dir(t.path().join("extensions"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

fn evil_zip(name: &str) -> Vec<u8> {
    zip_bytes(&[("manifest.json", MV3.as_bytes()), (name, b"pwned")])
}

#[test]
fn unsafe_zip_entries_are_rejected() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    for (i, name) in [
        "../evil.txt",
        "a/../../evil.txt",
        "/abs/evil.txt",
        "..\\evil.txt",
        "a\\b.txt",
        "C:/evil.txt",
        "dir/../../../evil.txt",
    ]
    .iter()
    .enumerate()
    {
        let p = t.path().join(format!("evil{i}.zip"));
        fs::write(&p, evil_zip(name)).unwrap();
        let r = m.install_file(&p);
        assert!(matches!(r, Err(ExtError::BadPackage(_))), "{name}: {r:?}");
    }
    assert!(!t.path().join("evil.txt").exists());
    assert!(!t.path().join("extensions").join("evil.txt").exists());
    assert!(m.list().is_empty());
    let names: Vec<_> = fs::read_dir(t.path().join("extensions"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(
        names.is_empty(),
        "failed installs leave nothing behind: {names:?}"
    );
}

#[test]
fn symlink_entries_are_rejected() {
    let t = tempdir().unwrap();
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    w.start_file("manifest.json", o).unwrap();
    w.write_all(MV3.as_bytes()).unwrap();
    w.add_symlink("link", "/etc/passwd", o).unwrap();
    let p = t.path().join("sym.zip");
    fs::write(&p, w.finish().unwrap().into_inner()).unwrap();
    let mut m = manager(t.path());
    assert!(matches!(m.install_file(&p), Err(ExtError::BadPackage(_))));
}

#[test]
fn package_without_manifest_or_with_bad_manifest_fails() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let p = t.path().join("nomanifest.zip");
    fs::write(&p, zip_bytes(&[("a.txt", b"x")])).unwrap();
    assert!(matches!(m.install_file(&p), Err(ExtError::BadPackage(_))));

    for (name, manifest) in [
        (
            "mv1.zip",
            r#"{"manifest_version":1,"name":"a","version":"1"}"#,
        ),
        (
            "mv4.zip",
            r#"{"manifest_version":4,"name":"a","version":"1"}"#,
        ),
        ("noname.zip", r#"{"manifest_version":3,"version":"1"}"#),
        ("nover.zip", r#"{"manifest_version":3,"name":"a"}"#),
        ("json.zip", "{not json"),
    ] {
        let p = t.path().join(name);
        fs::write(&p, zip_bytes(&[("manifest.json", manifest.as_bytes())])).unwrap();
        assert!(
            matches!(m.install_file(&p), Err(ExtError::BadManifest(_))),
            "{name}"
        );
    }
    assert!(m.list().is_empty());

    let other = t.path().join("a.txt");
    fs::write(&other, "x").unwrap();
    assert!(matches!(
        m.install_file(&other),
        Err(ExtError::Unsupported(_))
    ));
    assert!(matches!(
        m.install_file(&t.path().join("missing.crx")),
        Err(ExtError::Io(_))
    ));
}

#[test]
fn unpacked_install_is_recorded_and_survives_reload() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "dev",
        &[("manifest.json", MV3), ("a.js", "1")],
    );
    assert_eq!(
        m.get(&id).unwrap().dir,
        t.path().join("src/dev").canonicalize().unwrap()
    );

    let record = fs::read_to_string(t.path().join("extensions/unpacked.json")).unwrap();
    assert!(record.contains("dev"), "{record}");

    // Installing the same directory again keeps one entry.
    assert_eq!(m.install_unpacked(&t.path().join("src/dev")).unwrap(), id);
    assert_eq!(m.list().len(), 1);

    let mut m2 = manager(t.path());
    assert_eq!(m2.list().len(), 1);
    assert_eq!(m2.list()[0].id, id);

    // Uninstall forgets the record but leaves the user's directory.
    m2.uninstall(&id).unwrap();
    assert!(t.path().join("src/dev/manifest.json").is_file());
    assert!(manager(t.path()).list().is_empty());
    assert!(matches!(m2.uninstall(&id), Err(ExtError::Io(_))));
}

#[test]
fn bad_entries_are_skipped_on_load() {
    let t = tempdir().unwrap();
    let ext_dir = t.path().join("extensions");
    let bogus = ext_dir.join("a".repeat(32));
    fs::create_dir_all(&bogus).unwrap();
    fs::write(bogus.join("manifest.json"), "{oops").unwrap();
    fs::create_dir_all(ext_dir.join("not-an-id")).unwrap();
    fs::write(ext_dir.join("unpacked.json"), r#"["/definitely/not/here"]"#).unwrap();
    fs::write(ext_dir.join("state.json"), "garbage").unwrap();
    let m = manager(t.path());
    assert!(m.list().is_empty());
}

#[test]
fn enabled_flags_persist_and_uninstall_cleans_up() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let p = t.path().join("e.zip");
    fs::write(&p, zip_of(&ext_files(&[("a.js", "1")]))).unwrap();
    let id = m.install_file(&p).unwrap();
    m.set_enabled(&id, false).unwrap();
    assert!(!m.get(&id).unwrap().enabled);
    assert!(!manager(t.path()).get(&id).unwrap().enabled);
    m.set_enabled(&id, true).unwrap();
    assert!(manager(t.path()).get(&id).unwrap().enabled);
    assert!(matches!(m.set_enabled("nope", true), Err(ExtError::Io(_))));

    // Storage and dynamic rules are removed with the extension.
    let storage = t.path().join("storage");
    fs::write(storage.join(format!("{id}.json")), "{}").unwrap();
    fs::write(storage.join(format!("{id}.dnr.json")), "[]").unwrap();
    m.uninstall(&id).unwrap();
    assert!(!t.path().join("extensions").join(&id).exists());
    assert!(!storage.join(format!("{id}.json")).exists());
    assert!(!storage.join(format!("{id}.dnr.json")).exists());
    assert!(m.get(&id).is_none());
}

#[test]
fn uninstall_never_touches_paths_outside_the_extensions_dir() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    fs::create_dir_all(t.path().join("victim")).unwrap();
    for id in ["../victim", "..", "", "/"] {
        assert!(m.uninstall(id).is_err());
    }
    assert!(t.path().join("victim").is_dir());
}

#[test]
fn popups_icons_and_permissions() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let mv3 = install_unpacked(
        &mut m,
        t.path(),
        "mv3",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"A","version":"1","action":{"default_popup":"popup.html"},
                    "icons":{"16":"i16.png","48":"i48.png","128":"i128.png"},
                    "permissions":["storage","tabs"],"host_permissions":["https://*.example.com/*"]}"#,
            ),
            ("popup.html", "<p>"),
            ("i16.png", ""),
            ("i48.png", ""),
            ("i128.png", ""),
        ],
    );
    let mv2 = install_unpacked(
        &mut m,
        t.path(),
        "mv2",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":2,"name":"B","version":"1","browser_action":{"default_popup":"b.html"},
                    "icons":{"16":"small.png","24":"mid.png"},
                    "permissions":["storage","https://api.test/*","<all_urls>"]}"#,
            ),
            ("small.png", ""),
            ("mid.png", ""),
        ],
    );
    let page = install_unpacked(
        &mut m,
        t.path(),
        "pa",
        &[(
            "manifest.json",
            r#"{"manifest_version":2,"name":"C","version":"1","page_action":{"default_popup":"p.html"}}"#,
        )],
    );
    let plain = install_unpacked(
        &mut m,
        t.path(),
        "plain",
        &[(
            "manifest.json",
            r#"{"manifest_version":2,"name":"D","version":"1"}"#,
        )],
    );

    let a = m.get(&mv3).unwrap();
    assert_eq!(a.popup.as_deref(), Some("popup.html"));
    assert_eq!(
        a.icon.as_ref().unwrap().file_name().unwrap(),
        "i48.png",
        "smallest icon >= 32px"
    );
    assert_eq!(a.permissions, ["storage", "tabs"]);
    assert_eq!(a.host_permissions, ["https://*.example.com/*"]);

    let b = m.get(&mv2).unwrap();
    assert_eq!(b.popup.as_deref(), Some("b.html"));
    assert_eq!(
        b.icon.as_ref().unwrap().file_name().unwrap(),
        "mid.png",
        "largest when none >= 32px"
    );
    assert_eq!(b.permissions, ["storage"]);
    assert_eq!(b.host_permissions, ["https://api.test/*", "<all_urls>"]);

    assert_eq!(m.get(&page).unwrap().popup.as_deref(), Some("p.html"));
    let d = m.get(&plain).unwrap();
    assert_eq!((d.popup.clone(), d.icon.clone()), (None, None));
}

fn i18n_ext(t: &std::path::Path, m: &mut ExtensionManager) -> String {
    install_unpacked(
        m,
        t,
        "i18n",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"__MSG_extName__","version":"1","description":"__MSG_extDesc__",
                    "default_locale":"en","action":{"default_title":"__MSG_extName__"}}"#,
            ),
            (
                "_locales/en/messages.json",
                r#"{"extName":{"message":"Hello Ext"},"extDesc":{"message":"English description"}}"#,
            ),
            (
                "_locales/ru/messages.json",
                r#"{"extName":{"message":"Привет"}}"#,
            ),
            (
                "_locales/pt_BR/messages.json",
                r#"{"extName":{"message":"Olá"}}"#,
            ),
        ],
    )
}

#[test]
fn msg_substitution_with_locale_fallback() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = i18n_ext(t.path(), &mut m);
    let e = m.get(&id).unwrap();
    assert_eq!(
        (e.name.as_str(), e.description.as_str()),
        ("Hello Ext", "English description")
    );

    m.set_ui_language("ru");
    let e = m.get(&id).unwrap();
    assert_eq!(e.name, "Привет");
    assert_eq!(
        e.description, "English description",
        "missing key falls back to default_locale"
    );

    m.set_ui_language("ru-RU");
    assert_eq!(m.get(&id).unwrap().name, "Привет", "language part is used");
    m.set_ui_language("pt-BR");
    assert_eq!(m.get(&id).unwrap().name, "Olá");
    m.set_ui_language("de");
    assert_eq!(
        m.get(&id).unwrap().name,
        "Hello Ext",
        "unknown language uses default_locale"
    );
    m.set_ui_language("en");
    assert_eq!(m.get(&id).unwrap().name, "Hello Ext");
}

#[test]
fn unknown_msg_token_is_kept() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "nomsg",
        &[(
            "manifest.json",
            r#"{"manifest_version":3,"name":"__MSG_nope__","version":"1"}"#,
        )],
    );
    assert_eq!(m.get(&id).unwrap().name, "__MSG_nope__");
}

#[test]
fn error_display() {
    assert!(ExtError::BadPackage("x".into()).to_string().contains('x'));
    assert!(ExtError::BadManifest("y".into()).to_string().contains('y'));
    assert!(ExtError::Unsupported("z".into()).to_string().contains('z'));
    let io = ExtError::from(std::io::Error::other("boom"));
    assert!(io.to_string().contains("boom"));
    let e: &dyn std::error::Error = &io;
    assert!(e.source().is_some());
}
