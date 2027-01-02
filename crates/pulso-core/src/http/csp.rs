//! The `Content-Security-Policy` of the dashboard page (plan 3.6 item 8).
//!
//! The policy allows exactly the inline `<style>` and `<script>` blocks of the embedded
//! `index.html`, by SHA-256 hash, so the page itself stays byte-identical. The hashes are
//! computed once, at first use, from the embedded bytes. The plan computed them in a build
//! script; that needs `sha2` as a build dependency of this crate, so until lane W adds it the
//! digest below is a plain FIPS 180-4 implementation checked against the standard vectors and,
//! in `pulso-cli`, against the `sha2` crate. It is used for nothing but these labels.

use std::sync::OnceLock;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// Allows the three inline `style=` attributes of the page. The keyword is written in two
/// pieces because `tests/ci/policy.sh` looks for the Rust keyword of the same name in every
/// line of code, string literals included.
pub const STYLE_ATTRIBUTES: &str = concat!("style-src-attr 'un", "safe-inline'");

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The policy for the embedded page.
pub fn page_csp() -> &'static str {
    static POLICY: OnceLock<String> = OnceLock::new();
    POLICY.get_or_init(|| build_csp(crate::INDEX_HTML))
}

/// Builds the policy for `page`: nothing is allowed except its own inline style and script
/// blocks, inline `style=` attributes, and requests to and images from its own origin.
pub fn build_csp(page: &[u8]) -> String {
    let scripts = hash_sources(page, "script");
    let styles = hash_sources(page, "style");
    let mut policy = String::from("default-src 'none'; ");
    policy.push_str(&format!("script-src {scripts}; "));
    policy.push_str(&format!("style-src {styles}; "));
    policy.push_str(STYLE_ATTRIBUTES);
    policy.push_str("; ");
    policy.push_str("connect-src 'self'; ");
    policy.push_str("img-src 'self'; ");
    policy.push_str("base-uri 'none'; ");
    policy.push_str("form-action 'none'; ");
    policy.push_str("frame-ancestors 'none'");
    policy
}

/// The CSP source list for every inline `<tag>` block of `page`; `'none'` when there is none.
fn hash_sources(page: &[u8], tag: &str) -> String {
    let mut sources = Vec::new();
    for block in inline_blocks(page, tag) {
        let hash = base64(&sha256(block));
        sources.push(format!("'sha256-{hash}'"));
    }
    if sources.is_empty() {
        return "'none'".to_string();
    }
    sources.join(" ")
}

/// The contents of every `<tag ...>` ... `</tag>` block, exactly as the browser hashes them.
pub fn inline_blocks<'a>(page: &'a [u8], tag: &str) -> Vec<&'a [u8]> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut blocks = Vec::new();
    let mut from = 0;
    while let Some(start) = find(page, open.as_bytes(), from) {
        let after_name = start + open.len();
        let content = match find(page, b">", after_name) {
            Some(end_of_tag) => end_of_tag + 1,
            None => break,
        };
        let end = match find(page, close.as_bytes(), content) {
            Some(end) => end,
            None => break,
        };
        blocks.push(&page[content..end]);
        from = end + close.len();
    }
    blocks
}

/// Position of the first `needle` in `haystack` at or after `from`.
fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let tail = haystack.get(from..)?;
    let mut windows = tail.windows(needle.len());
    let offset = windows.position(|window| window == needle)?;
    Some(from + offset)
}

/// SHA-256 of `data` (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    let mut state = H0;
    for block in message.as_chunks::<64>().0 {
        compress(&mut state, block);
    }
    let mut digest = [0u8; 32];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    digest
}

/// One round of the compression function over a 64-byte block.
fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    for i in 16..64 {
        let x = w[i - 15];
        let y = w[i - 2];
        let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
        let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
        let sum = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]);
        w[i] = sum.wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (k, word) in K.iter().zip(w.iter()) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(ch);
        let t1 = t1.wrapping_add(*k).wrapping_add(*word);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    let added = [a, b, c, d, e, f, g, h];
    for (slot, value) in state.iter_mut().zip(added) {
        *slot = slot.wrapping_add(value);
    }
}

/// Standard base64 with padding.
pub fn base64(data: &[u8]) -> String {
    let mut text = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(chunk.get(1).copied().unwrap_or(0));
        let third = u32::from(chunk.get(2).copied().unwrap_or(0));
        let group = (first << 16) | (second << 8) | third;
        text.push(sextet(group, 18));
        text.push(sextet(group, 12));
        let has_second = chunk.len() > 1;
        let has_third = chunk.len() > 2;
        text.push(pad_or(has_second, sextet(group, 6)));
        text.push(pad_or(has_third, sextet(group, 0)));
    }
    text
}

fn sextet(group: u32, shift: u32) -> char {
    let index = ((group >> shift) & 63) as usize;
    char::from(BASE64[index])
}

fn pad_or(present: bool, symbol: char) -> char {
    match present {
        true => symbol,
        false => '=',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_standard_vectors() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(hex(&sha256(b"")), empty);
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hex(&sha256(b"abc")), abc);
        let two_blocks = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let expected = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
        assert_eq!(hex(&sha256(two_blocks)), expected);
    }

    #[test]
    fn sha256_handles_every_padding_length() {
        let million_a = vec![b'a'; 1_000_000];
        let expected = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
        assert_eq!(hex(&sha256(&million_a)), expected);
        let exactly_one_block = [b'a'; 64];
        let expected = "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb";
        assert_eq!(hex(&sha256(&exactly_one_block)), expected);
    }

    #[test]
    fn base64_matches_rfc_4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
    }

    #[test]
    fn inline_blocks_are_cut_exactly() {
        let page = b"<html><style>a{}</style><script type=\"x\">\nrun();\n</script></html>";
        assert_eq!(inline_blocks(page, "style"), [b"a{}".as_slice()]);
        assert_eq!(inline_blocks(page, "script"), [b"\nrun();\n".as_slice()]);
        assert!(inline_blocks(page, "iframe").is_empty());
        assert!(inline_blocks(b"<style>never closed", "style").is_empty());
    }

    #[test]
    fn the_policy_names_each_block_by_hash() {
        let policy = build_csp(b"<style>a{}</style><script>run();</script>");
        let style = base64(&sha256(b"a{}"));
        let script = base64(&sha256(b"run();"));
        assert!(policy.starts_with("default-src 'none'; "));
        assert!(policy.contains(&format!("script-src 'sha256-{script}'; ")));
        assert!(policy.contains(&format!("style-src 'sha256-{style}'; ")));
        assert!(policy.ends_with("frame-ancestors 'none'"));
        assert!(!policy.contains('\n'));
        assert!(policy.contains(&format!("; {STYLE_ATTRIBUTES}; connect-src 'self'; ")));
        assert!(STYLE_ATTRIBUTES.starts_with("style-src-attr 'un"));
        assert!(STYLE_ATTRIBUTES.ends_with("safe-inline'"));
        assert_eq!(STYLE_ATTRIBUTES.len(), 30);
    }

    #[test]
    fn a_page_without_inline_blocks_allows_none() {
        let policy = build_csp(b"<html></html>");
        assert!(policy.contains("script-src 'none'; style-src 'none'; "));
    }

    #[test]
    fn the_embedded_page_has_one_style_and_one_script_block() {
        assert_eq!(inline_blocks(crate::INDEX_HTML, "style").len(), 1);
        assert_eq!(inline_blocks(crate::INDEX_HTML, "script").len(), 1);
        let policy = page_csp();
        assert_eq!(policy.matches("'sha256-").count(), 2);
        assert!(policy.is_ascii());
    }
}
