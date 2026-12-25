//! Path-safety and file helpers shared by the other modules.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Splits a relative path into plain components.
///
/// Rejects NUL, backslashes, `..`, drive-like components (`C:`), and a doubled leading slash.
/// One leading `/` is accepted only when `allow_leading_slash` is set (URL paths); empty and `.`
/// components are dropped.
pub fn clean_rel(rel: &str, allow_leading_slash: bool) -> Option<Vec<&str>> {
    if rel.contains('\0') || rel.contains('\\') {
        return None;
    }
    let mut s = rel;
    if let Some(rest) = s.strip_prefix('/') {
        if !allow_leading_slash || rest.starts_with('/') {
            return None;
        }
        s = rest;
    }
    let mut out = Vec::new();
    for c in s.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            c if c.contains(':') => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// Joins `rel` below `dir` lexically (after [`clean_rel`]) without touching the file system.
pub fn join_rel(dir: &Path, rel: &str) -> Option<PathBuf> {
    let comps = clean_rel(rel, true)?;
    if comps.is_empty() {
        return None;
    }
    let mut p = dir.to_path_buf();
    for c in comps {
        p.push(c);
    }
    Some(p)
}

/// Resolves `rel` inside `dir` and returns the canonical path only when it stays inside `dir`
/// (so symlinks pointing out are refused).
pub fn resolve_in(dir: &Path, rel: &str) -> Option<PathBuf> {
    let candidate = join_rel(dir, rel)?;
    let canon = candidate.canonicalize().ok()?;
    let base = dir.canonicalize().ok()?;
    canon.starts_with(&base).then_some(canon)
}

/// Percent-decodes a URL path. Invalid escapes stay literal. Returns `None` for non-UTF-8 output.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Writes `data` to `path` through a temporary sibling file and a rename.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Moves a corrupt file aside to `<name>.bak` (best effort).
pub fn quarantine(path: &Path) {
    let mut bak = path.as_os_str().to_owned();
    bak.push(".bak");
    let _ = fs::rename(path, PathBuf::from(bak));
}
