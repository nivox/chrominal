const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const INVALID: u8 = 0xFF;
const WHITESPACE: u8 = 0xFE;
const PAD: u8 = 0xFD;

const DECODE_LUT: [u8; 256] = {
    let mut lut = [INVALID; 256];
    let mut i = 0;
    while i < 26 {
        lut[(b'A' as usize) + i] = i as u8;
        lut[(b'a' as usize) + i] = (i + 26) as u8;
        i += 1;
    }
    let mut d = 0;
    while d < 10 {
        lut[(b'0' as usize) + d] = (d + 52) as u8;
        d += 1;
    }
    lut[b'+' as usize] = 62;
    lut[b'/' as usize] = 63;
    lut[b'=' as usize] = PAD;
    lut[b' ' as usize] = WHITESPACE;
    lut[b'\n' as usize] = WHITESPACE;
    lut[b'\r' as usize] = WHITESPACE;
    lut[b'\t' as usize] = WHITESPACE;
    lut[0x0C] = WHITESPACE;
    lut
};

pub fn encode(input: &[u8]) -> String {
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize]);
        out.push(TABLE[((n >> 12) & 0x3f) as usize]);
        out.push(TABLE[((n >> 6) & 0x3f) as usize]);
        out.push(TABLE[(n & 0x3f) as usize]);
    }
    match rem.len() {
        1 => {
            let n = (rem[0] as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize]);
            out.push(TABLE[((n >> 12) & 0x3f) as usize]);
            out.push(b'=');
            out.push(b'=');
        }
        2 => {
            let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize]);
            out.push(TABLE[((n >> 12) & 0x3f) as usize]);
            out.push(TABLE[((n >> 6) & 0x3f) as usize]);
            out.push(b'=');
        }
        _ => {}
    }
    // Safety: `TABLE` and `b'='` are strictly ASCII.
    unsafe { String::from_utf8_unchecked(out) }
}

pub fn decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);

    // Fast path: 4-byte aligned chunks with no whitespace or padding.
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let a = DECODE_LUT[bytes[i] as usize];
        let b = DECODE_LUT[bytes[i + 1] as usize];
        let c = DECODE_LUT[bytes[i + 2] as usize];
        let d = DECODE_LUT[bytes[i + 3] as usize];
        if (a | b | c | d) < 64 {
            let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
            out.push(n as u8);
            i += 4;
        } else {
            break;
        }
    }

    if i == bytes.len() {
        return Ok(out);
    }

    // Slow path for tail, padding, or inputs containing whitespace.
    let mut quad = [0u8; 4];
    let mut qlen = 0usize;
    let mut padding = 0usize;
    for &raw in &bytes[i..] {
        let v = DECODE_LUT[raw as usize];
        if v == WHITESPACE {
            continue;
        }
        if v == PAD {
            padding += 1;
            quad[qlen] = 0;
            qlen += 1;
        } else if v < 64 {
            if padding > 0 {
                return Err("unexpected data after base64 padding".to_string());
            }
            quad[qlen] = v;
            qlen += 1;
        } else {
            return Err(format!("invalid base64 byte: 0x{raw:02x}"));
        }
        if qlen == 4 {
            if padding > 2 {
                return Err("invalid base64 length or padding".to_string());
            }
            let n = ((quad[0] as u32) << 18)
                | ((quad[1] as u32) << 12)
                | ((quad[2] as u32) << 6)
                | (quad[3] as u32);
            out.push((n >> 16) as u8);
            if padding < 2 {
                out.push((n >> 8) as u8);
            }
            if padding < 1 {
                out.push(n as u8);
            }
            qlen = 0;
        }
    }

    if qlen != 0 || padding > 2 {
        return Err("invalid base64 length or padding".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_rfc4648_vectors() {
        let cases = [
            (b"".as_slice(), ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
        ];
        for (raw, expected) in cases {
            assert_eq!(encode(raw), expected);
            assert_eq!(decode(expected).unwrap(), raw);
        }
    }

    #[test]
    fn decode_ignores_whitespace_and_rejects_bad_input() {
        assert_eq!(decode("Zm9v\nYmFy ").unwrap(), b"foobar");
        assert!(decode("abc").is_err());
        assert!(decode("@@@=").is_err());
    }
}
