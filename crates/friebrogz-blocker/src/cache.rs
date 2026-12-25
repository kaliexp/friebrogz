use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

pub(crate) const ENGINE_FILE: &str = "engine.dat";
pub(crate) const RESOURCES_FILE: &str = "resources.json";
pub(crate) const UPDATED_FILE: &str = "updated";
pub(crate) const LISTS_DIR: &str = "lists";

/// Writes `path` through a sibling temp file and a rename, so readers never see a partial file.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// List ids come from settings and may be arbitrary; keep file names safe.
pub(crate) fn list_file_name(id: &str) -> String {
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.txt")
}
