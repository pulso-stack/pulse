//! Test support, compiled only for tests and with the `test-seams` feature: a minimal zip
//! writer for download fixtures and a fake signer check. Never part of the shipped app.

use std::path::Path;

use crate::fetch::{SignerCheck, SignerVerdict};

/// CRC-32 (IEEE) of `data`, as zip stores it.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn small(value: usize) -> u16 {
    u16::try_from(value).expect("value fits a test zip")
}

fn wide(value: usize) -> u32 {
    u32::try_from(value).expect("value fits a test zip")
}

/// `data` as a deflate stream made of stored (uncompressed) blocks.
fn deflate_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let chunks: Vec<&[u8]> = data.chunks(0xFFFF).collect();
    if chunks.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunks.len();
        let length = small(chunk.len());
        out.push(u8::from(last));
        put16(&mut out, length);
        put16(&mut out, !length);
        out.extend_from_slice(chunk);
    }
    out
}

/// The fields a local header and a central directory record share.
struct Header<'a> {
    method: u16,
    crc: u32,
    stored_len: u32,
    real_len: u32,
    name: &'a [u8],
}

fn put_header(out: &mut Vec<u8>, header: &Header<'_>) {
    put16(out, 20); // version needed
    put16(out, 0); // flags
    put16(out, header.method);
    put16(out, 0); // time 00:00:00
    put16(out, 0x5C21); // date 2026-01-01
    put32(out, header.crc);
    put32(out, header.stored_len);
    put32(out, header.real_len);
    put16(out, small(header.name.len()));
    put16(out, 0); // extra field length
}

/// Builds a zip archive from `(name, content)` pairs, in order. Names are written exactly
/// as given, so hostile names (`../x`) can be produced. With `deflate` the entries use the
/// deflate method (stored blocks), otherwise they are stored.
pub fn build_zip(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    let method: u16 = if deflate { 8 } else { 0 };
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let body = if deflate {
            deflate_stored(data)
        } else {
            data.to_vec()
        };
        let header = Header {
            method,
            crc: crc32(data),
            stored_len: wide(body.len()),
            real_len: wide(data.len()),
            name: name.as_bytes(),
        };
        let offset = wide(out.len());
        put32(&mut out, 0x0403_4B50);
        put_header(&mut out, &header);
        out.extend_from_slice(header.name);
        out.extend_from_slice(&body);

        put32(&mut central, 0x0201_4B50);
        put16(&mut central, 20); // version made by (MS-DOS)
        put_header(&mut central, &header);
        put16(&mut central, 0); // comment length
        put16(&mut central, 0); // disk number
        put16(&mut central, 0); // internal attributes
        put32(&mut central, 0); // external attributes
        put32(&mut central, offset);
        central.extend_from_slice(header.name);
    }
    let count = small(entries.len());
    let central_offset = wide(out.len());
    let central_len = wide(central.len());
    out.extend_from_slice(&central);
    put32(&mut out, 0x0605_4B50);
    put16(&mut out, 0); // this disk
    put16(&mut out, 0); // disk with the central directory
    put16(&mut out, count);
    put16(&mut out, count);
    put32(&mut out, central_len);
    put32(&mut out, central_offset);
    put16(&mut out, 0); // comment length
    out
}

/// Signer check that answers from a table instead of looking at the file.
#[derive(Debug, Clone)]
pub struct FakeSigner {
    default: SignerVerdict,
    by_name: Vec<(String, SignerVerdict)>,
}

impl FakeSigner {
    /// Every file gets `verdict`.
    pub fn all(verdict: SignerVerdict) -> Self {
        Self {
            default: verdict,
            by_name: Vec::new(),
        }
    }

    /// The file called `name` gets `verdict` instead of the default.
    pub fn with(mut self, name: &str, verdict: SignerVerdict) -> Self {
        self.by_name.push((name.to_owned(), verdict));
        self
    }
}

impl SignerCheck for FakeSigner {
    fn verdict(&self, file: &Path) -> SignerVerdict {
        let name = file.file_name().map(|name| name.to_string_lossy());
        let found = self
            .by_name
            .iter()
            .find(|(known, _)| name.as_deref() == Some(known.as_str()));
        match found {
            Some((_, verdict)) => *verdict,
            None => self.default,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_of_known_text() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn stored_deflate_blocks() {
        assert_eq!(deflate_stored(b""), [1, 0, 0, 0xFF, 0xFF]);
        assert_eq!(deflate_stored(b"ab"), [1, 2, 0, 0xFD, 0xFF, b'a', b'b']);
        let big = vec![7u8; 0xFFFF + 1];
        let stream = deflate_stored(&big);
        assert_eq!(stream.len(), big.len() + 10);
        assert_eq!(stream[0], 0);
        assert_eq!(stream[5 + 0xFFFF], 1);
    }

    #[test]
    fn fake_signer_answers_by_file_name() {
        let signer = FakeSigner::all(SignerVerdict::Trusted);
        let signer = signer.with("adb.exe", SignerVerdict::Invalid);
        let adb = signer.verdict(Path::new("/x/adb.exe"));
        assert_eq!(adb, SignerVerdict::Invalid);
        let other = signer.verdict(Path::new("/x/other.dll"));
        assert_eq!(other, SignerVerdict::Trusted);
    }
}
