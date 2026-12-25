//! Atomic writes and corrupt-file quarantine shared by settings, session and history.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes `<path>.tmp`, fsyncs it, then renames over `path`.
pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = with_suffix(path, ".tmp");
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Moves a corrupt file to `<path>.bak`, replacing an older backup.
pub(crate) fn quarantine(path: &Path) {
    let bak = with_suffix(path, ".bak");
    match fs::rename(path, &bak) {
        Ok(()) => log::warn!("corrupt file {} moved to {}", path.display(), bak.display()),
        Err(e) => log::warn!("corrupt file {} could not be moved aside: {e}", path.display()),
    }
}

/// Reads JSON from `path`, ignoring a leading UTF-8 byte order mark. Missing file gives `None`;
/// unparsable content is quarantined and gives `None`.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read {}: {e}", path.display());
            }
            return None;
        }
    };
    // Editors such as Windows Notepad add a UTF-8 byte order mark; JSON parsers reject it.
    let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    match serde_json::from_slice(json) {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("cannot parse {}: {e}", path.display());
            quarantine(path);
            None
        }
    }
}

pub(crate) fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    atomic_write(path, &data)
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Doc {
        name: String,
        n: u32,
    }

    fn doc() -> Doc {
        Doc { name: "abc".into(), n: 7 }
    }

    #[test]
    fn utf8_bom_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(&serde_json::to_vec(&doc()).unwrap());
        fs::write(&path, bytes).unwrap();
        assert_eq!(read_json::<Doc>(&path), Some(doc()));
        assert!(path.exists(), "a file with a BOM is not corrupt");
        assert!(!with_suffix(&path, ".bak").exists());
    }

    #[test]
    fn unreadable_content_is_quarantined_with_its_bytes_intact() {
        let full = serde_json::to_vec_pretty(&doc()).unwrap();
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("truncated", full[..full.len() / 2].to_vec()),
            ("empty", Vec::new()),
            ("wrong types", br#"{"name":5,"n":"x"}"#.to_vec()),
            ("not json", b"hello".to_vec()),
            ("UTF-16 byte order mark", vec![0xFF, 0xFE, 0x7B, 0x00]),
        ];
        for (label, content) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("doc.json");
            fs::write(&path, &content).unwrap();
            assert_eq!(read_json::<Doc>(&path), None, "{label}");
            assert!(!path.exists(), "{label}: the bad file is moved aside");
            assert_eq!(fs::read(with_suffix(&path, ".bak")).unwrap(), content, "{label}");
        }
    }

    #[test]
    fn a_missing_file_is_not_quarantined() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.json");
        assert_eq!(read_json::<Doc>(&path), None);
        assert!(!with_suffix(&path, ".bak").exists());
    }
}
