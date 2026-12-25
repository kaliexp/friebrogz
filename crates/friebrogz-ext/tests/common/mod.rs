#![allow(dead_code)]

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use friebrogz_ext::ExtensionManager;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

pub const MV3: &str = r#"{"manifest_version":3,"name":"T","version":"1.0"}"#;

/// Builds a zip, alternating deflated and stored entries.
pub fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    for (i, (name, data)) in entries.iter().enumerate() {
        let method = if i % 2 == 0 {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        w.start_file(
            *name,
            SimpleFileOptions::default().compression_method(method),
        )
        .unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Independent implementation of the Chrome ID algorithm.
pub fn id_of(data: &[u8]) -> String {
    let h = Sha256::digest(data);
    let mut s = String::new();
    for b in &h[..16] {
        s.push((b'a' + (b >> 4)) as char);
        s.push((b'a' + (b & 15)) as char);
    }
    s
}

pub fn first16(data: &[u8]) -> [u8; 16] {
    let h = Sha256::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&h[..16]);
    out
}

pub fn varint(mut n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

fn field(num: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = varint(num << 3 | 2);
    out.extend(varint(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

/// CRX3 container. `crx_id` goes into `signed_header_data`, `key` into a sha256_with_rsa proof.
pub fn crx3(zip: &[u8], crx_id: Option<&[u8; 16]>, key: Option<&[u8]>) -> Vec<u8> {
    let mut header = Vec::new();
    if let Some(key) = key {
        let mut proof = field(1, key);
        proof.extend(field(2, b"signature"));
        header.extend(field(2, &proof));
    }
    if let Some(id) = crx_id {
        header.extend(field(10000, &field(1, id)));
    }
    let mut out = b"Cr24".to_vec();
    out.extend(3u32.to_le_bytes());
    out.extend((header.len() as u32).to_le_bytes());
    out.extend(header);
    out.extend_from_slice(zip);
    out
}

pub fn crx2(zip: &[u8], key: &[u8], sig: &[u8]) -> Vec<u8> {
    let mut out = b"Cr24".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend((key.len() as u32).to_le_bytes());
    out.extend((sig.len() as u32).to_le_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(sig);
    out.extend_from_slice(zip);
    out
}

/// Writes `files` (relative path, content) below `dir`.
pub fn write_files(dir: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
}

pub fn manager(root: &Path) -> ExtensionManager {
    ExtensionManager::load(&root.join("extensions"), &root.join("storage"))
}

/// Creates `root/src/<name>` with `files` and installs it unpacked. Returns the extension id.
pub fn install_unpacked(
    m: &mut ExtensionManager,
    root: &Path,
    name: &str,
    files: &[(&str, &str)],
) -> String {
    let dir = root.join("src").join(name);
    fs::create_dir_all(&dir).unwrap();
    write_files(&dir, files);
    m.install_unpacked(&dir).unwrap()
}
