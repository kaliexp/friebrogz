//! CRX2, CRX3, XPI and ZIP packages.
//!
//! Signatures are not verified in v1: installing a package is an explicit user action, and the
//! CRX header is only used to learn the extension ID.

use std::fs;
use std::io::{self, Cursor, Read};
use std::path::Path;

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::ExtError;
use crate::manifest;
use crate::util;

/// Largest package accepted, in bytes.
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
/// Largest total of extracted file sizes, in bytes.
pub const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;

/// A package split into its optional CRX-derived ID and the zip payload.
#[derive(Debug)]
pub struct Package<'a> {
    pub crx_id: Option<String>,
    pub zip: &'a [u8],
}

fn bad(msg: impl Into<String>) -> ExtError {
    ExtError::BadPackage(msg.into())
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn varint(b: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *b.get(*pos)?;
        *pos += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Walks a protobuf message and returns `(field, payload)` for length-delimited fields.
fn length_delimited(b: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < b.len() {
        let tag = varint(b, &mut pos)?;
        match tag & 7 {
            0 => {
                varint(b, &mut pos)?;
            }
            1 => pos = pos.checked_add(8)?,
            5 => pos = pos.checked_add(4)?,
            2 => {
                let len = usize::try_from(varint(b, &mut pos)?).ok()?;
                let end = pos.checked_add(len)?;
                out.push((tag >> 3, b.get(pos..end)?));
                pos = end;
            }
            _ => return None,
        }
        if pos > b.len() {
            return None;
        }
    }
    Some(out)
}

fn crx3_id(header: &[u8]) -> Result<Option<String>, ExtError> {
    let fields = length_delimited(header).ok_or_else(|| bad("malformed CRX3 header"))?;
    // signed_header_data (10000) -> SignedData.crx_id (1)
    for (field, data) in &fields {
        if *field == 10000 {
            let inner = length_delimited(data).ok_or_else(|| bad("malformed CRX3 signed data"))?;
            if let Some((_, id)) = inner.iter().find(|(f, _)| *f == 1) {
                return manifest::id_from_crx_id(id)
                    .map(Some)
                    .ok_or_else(|| bad("CRX3 crx_id is not 16 bytes"));
            }
        }
    }
    // Fallback: public key of the first sha256_with_rsa (2) / sha256_with_ecdsa (3) proof.
    for (field, data) in &fields {
        if *field == 2 || *field == 3 {
            let proof = length_delimited(data).ok_or_else(|| bad("malformed CRX3 key proof"))?;
            if let Some((_, key)) = proof.iter().find(|(f, _)| *f == 1) {
                return Ok(Some(manifest::id_from_bytes(key)));
            }
        }
    }
    Ok(None)
}

/// Detects the container by its magic bytes and returns the zip payload.
pub fn split(bytes: &[u8]) -> Result<Package<'_>, ExtError> {
    if bytes.starts_with(b"Cr24") {
        let version = u32_at(bytes, 4).ok_or_else(|| bad("truncated CRX header"))?;
        match version {
            3 => {
                let hlen = u32_at(bytes, 8).ok_or_else(|| bad("truncated CRX3 header"))? as usize;
                let end = 12usize
                    .checked_add(hlen)
                    .filter(|e| *e <= bytes.len())
                    .ok_or_else(|| bad("CRX3 header exceeds file"))?;
                Ok(Package {
                    crx_id: crx3_id(&bytes[12..end])?,
                    zip: &bytes[end..],
                })
            }
            2 => {
                let klen = u32_at(bytes, 8).ok_or_else(|| bad("truncated CRX2 header"))? as usize;
                let slen = u32_at(bytes, 12).ok_or_else(|| bad("truncated CRX2 header"))? as usize;
                let kstart = 16usize;
                let kend = kstart
                    .checked_add(klen)
                    .ok_or_else(|| bad("CRX2 key length overflow"))?;
                let end = kend
                    .checked_add(slen)
                    .filter(|e| *e <= bytes.len())
                    .ok_or_else(|| bad("CRX2 header exceeds file"))?;
                let key = &bytes[kstart..kend];
                if key.is_empty() {
                    return Err(bad("CRX2 has no public key"));
                }
                let h = Sha256::digest(key);
                Ok(Package {
                    crx_id: manifest::id_from_crx_id(&h[..16]),
                    zip: &bytes[end..],
                })
            }
            v => Err(bad(format!("unsupported CRX version {v}"))),
        }
    } else if bytes.starts_with(b"PK") {
        Ok(Package {
            crx_id: None,
            zip: bytes,
        })
    } else {
        Err(bad("not a CRX or zip file"))
    }
}

/// Extracts `zip` into `dest` (which must exist and be empty).
///
/// Entry names must be relative and free of `..`, backslashes, drive prefixes and NUL;
/// symlink entries are refused. Output is bounded by [`MAX_EXTRACTED_BYTES`].
pub fn extract(zip: &[u8], dest: &Path) -> Result<(), ExtError> {
    let mut archive =
        ZipArchive::new(Cursor::new(zip)).map_err(|e| bad(format!("invalid zip: {e}")))?;
    if archive.len() > MAX_ENTRIES {
        return Err(bad("too many entries"));
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| bad(format!("invalid zip entry: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| bad(format!("invalid zip entry name: {e}")))?
            .into_owned();
        let comps = util::clean_rel(&name, false)
            .ok_or_else(|| bad(format!("unsafe path in package: {name:?}")))?;
        if entry.is_symlink() {
            return Err(bad(format!("symlink in package: {name:?}")));
        }
        let mut target = dest.to_path_buf();
        for c in &comps {
            target.push(c);
        }
        if !target.starts_with(dest) {
            return Err(bad(format!("unsafe path in package: {name:?}")));
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if comps.is_empty() {
            return Err(bad(format!("unsafe path in package: {name:?}")));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let remaining = MAX_EXTRACTED_BYTES - total;
        let mut out = fs::File::create(&target)?;
        let written = io::copy(&mut (&mut entry).take(remaining + 1), &mut out)?;
        if written > remaining {
            return Err(bad("package is too large when extracted"));
        }
        total += written;
    }
    Ok(())
}
