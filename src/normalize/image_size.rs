//! Output width and height from the PNG, JPEG or WebP header, without decoding.

pub(super) fn dimensions(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (w, h) = (bytes.get(16..20)?, bytes.get(20..24)?);
        return Some((be32(w), be32(h)));
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return jpeg(bytes);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return webp(bytes);
    }
    None
}

fn be32(b: &[u8]) -> u64 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64
}

fn jpeg(bytes: &[u8]) -> Option<(u64, u64)> {
    let mut at = 2;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xff {
            return None;
        }
        let marker = bytes[at + 1];
        if marker == 0xff {
            at += 1;
            continue;
        }
        if marker == 0xd8 || (0xd0..=0xd7).contains(&marker) || marker == 0x01 {
            at += 2;
            continue;
        }
        let len = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            let sof = bytes.get(at + 5..at + 9)?;
            let h = u16::from_be_bytes([sof[0], sof[1]]) as u64;
            let w = u16::from_be_bytes([sof[2], sof[3]]) as u64;
            return Some((w, h));
        }
        at += 2 + len;
    }
    None
}

fn webp(bytes: &[u8]) -> Option<(u64, u64)> {
    let le16 = |i: usize| Some(u16::from_le_bytes([*bytes.get(i)?, *bytes.get(i + 1)?]) as u64);
    let le24 = |i: usize| {
        Some(u32::from_le_bytes([*bytes.get(i)?, *bytes.get(i + 1)?, *bytes.get(i + 2)?, 0]) as u64)
    };
    match bytes.get(12..16)? {
        b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
            Some((
                ((bits & 0x3fff) + 1) as u64,
                (((bits >> 14) & 0x3fff) + 1) as u64,
            ))
        }
        b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::dimensions;

    #[test]
    fn png_header() {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(2480u32.to_be_bytes());
        b.extend(1664u32.to_be_bytes());
        assert_eq!(dimensions(&b), Some((2480, 1664)));
    }

    #[test]
    fn jpeg_skips_segments_to_the_frame_header() {
        let mut b = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc4, 0, 3, 0];
        b.extend([0xff, 0xc0, 0, 11, 8]);
        b.extend(1342u16.to_be_bytes());
        b.extend(2000u16.to_be_bytes());
        assert_eq!(dimensions(&b), Some((2000, 1342)));
    }

    #[test]
    fn webp_extended_header() {
        let mut b = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        b.extend((1023u32).to_le_bytes()[..3].to_vec());
        b.extend((575u32).to_le_bytes()[..3].to_vec());
        assert_eq!(dimensions(&b), Some((1024, 576)));
    }

    #[test]
    fn truncated_or_unknown_bytes_have_no_size() {
        assert_eq!(dimensions(b"\x89PNG\r\n\x1a\n\0\0"), None);
        assert_eq!(dimensions(b"GIF89a"), None);
        assert_eq!(dimensions(b"\xff\xd8\xff"), None);
    }
}
