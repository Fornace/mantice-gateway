//! Lossless primary-JPEG admission for MPF multi-picture containers.
//! Retain every non-MPF marker and compressed scan byte without decoding.
use std::borrow::Cow;

pub(crate) fn jpeg_primary(data: &[u8]) -> Result<Cow<'_, [u8]>, String> {
    if !data.starts_with(b"\xff\xd8") {
        return Ok(Cow::Borrowed(data));
    }
    let mut cursor = 2;
    let mut mpf = None;
    let mut supported_frame = true;
    let (mut frame, mut quant, mut huffman, mut scan) = (false, false, false, false);
    let mut ended = false;
    while cursor < data.len() {
        let marker_start = cursor;
        if data[cursor] != 0xff {
            return Err("JPEG has invalid marker framing".into());
        }
        while data.get(cursor) == Some(&0xff) {
            cursor += 1;
        }
        let marker = *data.get(cursor).ok_or("JPEG has truncated marker")?;
        cursor += 1;
        if marker == 0xd9 {
            ended = true;
            break;
        }
        if marker == 0 || marker == 0xd8 || (0xd0..=0xd7).contains(&marker) {
            return Err("JPEG has unexpected standalone marker".into());
        }
        let length = data
            .get(cursor..cursor + 2)
            .ok_or("JPEG has truncated segment length")?;
        let length = u16::from_be_bytes([length[0], length[1]]) as usize;
        if length < 2 {
            return Err("JPEG has invalid segment length".into());
        }
        let segment = data
            .get(cursor + 2..cursor + length)
            .ok_or("JPEG has truncated segment")?;
        cursor += length;
        match marker {
            0xe2 if segment.starts_with(b"MPF\0") => {
                if mpf
                    .replace((marker_start..cursor, cursor - segment.len() + 4))
                    .is_some()
                {
                    return Err("JPEG has multiple MPF index segments".into());
                }
            }
            0xdb => quant |= !segment.is_empty(),
            0xc4 => huffman |= !segment.is_empty(),
            0xc0..=0xc2 => {
                if segment.len() < 6
                    || segment[0] != 8
                    || segment[1..3] == [0, 0]
                    || segment[3..5] == [0, 0]
                    || segment[5] != 3
                    || segment.len() != 15
                {
                    supported_frame = false;
                }
                frame = true;
            }
            0xda => {
                if !frame
                    || !quant
                    || !huffman
                    || segment.is_empty()
                    || !(1..=3).contains(&segment[0])
                    || segment.len() != 4 + 2 * segment[0] as usize
                {
                    return Err("JPEG has invalid scan header or missing coding tables".into());
                }
                scan = true;
                // Scan through stuffed FF00 bytes and restart markers, leaving
                // the next marker for the outer loop (including progressive scans).
                loop {
                    let offset = data[cursor..]
                        .iter()
                        .position(|b| *b == 0xff)
                        .ok_or("JPEG scan has no end marker")?;
                    cursor += offset;
                    let mut next = cursor + 1;
                    while data.get(next) == Some(&0xff) {
                        next += 1;
                    }
                    match data
                        .get(next)
                        .copied()
                        .ok_or("JPEG scan has truncated marker")?
                    {
                        0 | 0xd0..=0xd7 => cursor = next + 1,
                        _ => break,
                    }
                }
            }
            _ => {}
        }
    }
    if !ended || !scan {
        return Err("JPEG is incomplete: missing scan or EOI".into());
    }
    let Some((segment, tiff_base)) = mpf else {
        return Ok(Cow::Borrowed(data));
    };
    if !supported_frame {
        return Err("MPF primary admission requires 8-bit three-component frames".into());
    }
    let end = super::jpeg_mpf::primary_end(data, segment.clone(), tiff_base, cursor)?;
    let mut primary = Vec::with_capacity(end - segment.len());
    primary.extend_from_slice(&data[..segment.start]);
    primary.extend_from_slice(&data[segment.end..end]);
    Ok(Cow::Owned(primary))
}
