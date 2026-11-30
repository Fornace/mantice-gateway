//! Validate the MP Index before admitting only its primary JPEG.
use std::ops::Range;

pub(super) fn primary_end(
    data: &[u8],
    segment: Range<usize>,
    tiff_base: usize,
    observed_eoi: usize,
) -> Result<usize, String> {
    let tiff = data
        .get(tiff_base..segment.end)
        .ok_or("MPF TIFF is truncated")?;
    let little = match tiff.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Err("MPF TIFF byte order is invalid".into()),
    };
    let u16_at = |at: usize| -> Result<u16, String> {
        let bytes: [u8; 2] = tiff
            .get(at..at + 2)
            .ok_or("MPF field is truncated")?
            .try_into()
            .map_err(|_| "MPF field is truncated")?;
        Ok(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let u32_at = |at: usize| -> Result<u32, String> {
        let bytes: [u8; 4] = tiff
            .get(at..at + 4)
            .ok_or("MPF field is truncated")?
            .try_into()
            .map_err(|_| "MPF field is truncated")?;
        Ok(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    if u16_at(2)? != 42 {
        return Err("MPF TIFF magic is invalid".into());
    }
    let ifd = u32_at(4)? as usize;
    if ifd < 8 {
        return Err("MPF index overlaps the TIFF header".into());
    }
    let count = u16_at(ifd)? as usize;
    let table_end = ifd + 2 + count * 12 + 4;
    tiff.get(ifd..table_end).ok_or("MPF index is truncated")?;
    let mut images = None;
    let mut entries = None;
    for i in 0..count {
        let at = ifd + 2 + i * 12;
        let tag = u16_at(at)?;
        let kind = u16_at(at + 2)?;
        let values = u32_at(at + 4)? as usize;
        let value = u32_at(at + 8)? as usize;
        match tag {
            0xb001 if kind != 4 || values != 1 || images.replace(value).is_some() => {
                return Err("MPF NumberOfImages is invalid or repeated".into());
            }
            0xb002 if kind != 7 || entries.replace((value, values)).is_some() => {
                return Err("MPF entries are invalid or repeated".into());
            }
            _ => {}
        }
    }
    let images = images.ok_or("MPF NumberOfImages is missing")?;
    let (offset, bytes) = entries.ok_or("MPF entries are missing")?;
    if images < 2 {
        return Err("single-image MPF containers are unsupported".into());
    }
    if images > tiff.len() / 16 || bytes != images * 16 || offset < table_end {
        return Err("MPF entry count or table offset is invalid".into());
    }
    tiff.get(offset..offset + bytes)
        .ok_or("MPF entry table is truncated")?;
    let mut previous_end = 0;
    for i in 0..images {
        let at = offset + i * 16;
        let attributes = u32_at(at)?;
        let size = u32_at(at + 4)? as usize;
        let relative = u32_at(at + 8)? as usize;
        if (attributes >> 24) & 7 != 0
            || u16_at(at + 12)? as usize > images
            || u16_at(at + 14)? as usize > images
        {
            return Err("MPF entry format or dependency is invalid".into());
        }
        let start = if i == 0 {
            if relative != 0 || attributes & 0x00ff_ffff != 0x030000 {
                return Err("MPF first entry is not the primary JPEG".into());
            }
            0
        } else {
            tiff_base
                .checked_add(relative)
                .ok_or("MPF offset overflow")?
        };
        let end = start.checked_add(size).ok_or("MPF size overflow")?;
        let image = data
            .get(start..end)
            .ok_or("MPF image is outside the file")?;
        if size < 4
            || start < previous_end
            || !image.starts_with(b"\xff\xd8")
            || !image.ends_with(b"\xff\xd9")
        {
            return Err("MPF image boundaries are invalid or overlapping".into());
        }
        if i == 0 && (end != observed_eoi || segment.end > end) {
            return Err("MPF primary size does not match the parsed JPEG EOI".into());
        }
        previous_end = end;
    }
    // Sony MPF files can pad the enclosing container after the final indexed
    // JPEG. Every indexed image and the primary EOI were validated above.
    // Padding is not another image or payload: accept only zero-filled bytes.
    if data[previous_end..].iter().any(|byte| *byte != 0) {
        return Err("MPF final image has nonzero trailing data".into());
    }
    Ok(observed_eoi)
}
