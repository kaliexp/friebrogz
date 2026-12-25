//! Per-profile directory layout.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

fn ensure(dir: PathBuf) -> PathBuf {
    if let Err(e) = fs::create_dir_all(&dir) {
        log::warn!("cannot create {}: {e}", dir.display());
    }
    dir
}

impl Paths {
    /// `dirs::{config,data,cache}_dir()/Friebrogz`, all created.
    pub fn system() -> io::Result<Paths> {
        let missing = |what: &str| io::Error::new(io::ErrorKind::NotFound, format!("no {what} directory"));
        let config = dirs::config_dir().ok_or_else(|| missing("config"))?.join("Friebrogz");
        let data = dirs::data_dir().ok_or_else(|| missing("data"))?.join("Friebrogz");
        let cache = dirs::cache_dir().ok_or_else(|| missing("cache"))?.join("Friebrogz");
        Self::create(config, data, cache)
    }

    /// `root/{config,data,cache}`, all created.
    pub fn under(root: &Path) -> io::Result<Paths> {
        Self::create(root.join("config"), root.join("data"), root.join("cache"))
    }

    fn create(config: PathBuf, data: PathBuf, cache: PathBuf) -> io::Result<Paths> {
        fs::create_dir_all(&config)?;
        fs::create_dir_all(&data)?;
        fs::create_dir_all(&cache)?;
        Ok(Paths { config, data, cache })
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    pub fn session_file(&self) -> PathBuf {
        self.data.join("session.json")
    }

    pub fn history_file(&self) -> PathBuf {
        self.data.join("history.json")
    }

    pub fn servo_dir(&self) -> PathBuf {
        ensure(self.data.join("servo"))
    }

    pub fn http_cache_dir(&self) -> PathBuf {
        ensure(self.cache.join("http"))
    }

    pub fn blocker_dir(&self) -> PathBuf {
        ensure(self.cache.join("blocker"))
    }

    pub fn extensions_dir(&self) -> PathBuf {
        ensure(self.data.join("extensions"))
    }

    pub fn extension_storage_dir(&self) -> PathBuf {
        ensure(self.data.join("extension-storage"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_creates_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path()).unwrap();
        assert!(p.config.is_dir() && p.data.is_dir() && p.cache.is_dir());
        assert_eq!(p.settings_file(), tmp.path().join("config/settings.json"));
        assert_eq!(p.session_file(), tmp.path().join("data/session.json"));
        assert_eq!(p.history_file(), tmp.path().join("data/history.json"));
        for d in [
            p.servo_dir(),
            p.http_cache_dir(),
            p.blocker_dir(),
            p.extensions_dir(),
            p.extension_storage_dir(),
        ] {
            assert!(d.is_dir(), "{} missing", d.display());
        }
        assert!(tmp.path().join("cache/http").is_dir());
        assert!(tmp.path().join("data/extension-storage").is_dir());
    }
}
