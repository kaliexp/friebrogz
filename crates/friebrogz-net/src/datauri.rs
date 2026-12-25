//! Decoding of the `data:` URLs the blocker returns for redirect rules.

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD_INDIFFERENT;

/// `(content type, body)` of a `data:` URL, or `None` when it is malformed.
pub fn decode(uri: &str) -> Option<(String, Vec<u8>)> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let (mime, is_base64) = match meta.strip_suffix(";base64") {
        Some(m) => (m, true),
        None => (meta, false),
    };
    let mime = if mime.is_empty() { "text/plain" } else { mime };
    let body = if is_base64 {
        let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
        STANDARD_NO_PAD_INDIFFERENT.decode(cleaned).ok()?
    } else {
        percent_decode(payload)
    };
    Some((mime.to_owned(), body))
}

fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_plain() {
        assert_eq!(
            decode("data:application/javascript;base64,KGZ1bmN0aW9uKCl7fSkoKTs="),
            Some(("application/javascript".to_owned(), b"(function(){})();".to_vec()))
        );
        assert_eq!(decode("data:text/plain,a%20b%2"), Some(("text/plain".to_owned(), b"a b%2".to_vec())));
        assert_eq!(decode("data:;base64,AA=="), Some(("text/plain".to_owned(), vec![0])));
        assert_eq!(decode("data:image/gif;base64,!!"), None);
        assert_eq!(decode("https://x/"), None);
        assert_eq!(decode("data:nocomma"), None);
    }
}
