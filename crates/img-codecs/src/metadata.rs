use img_parts::jpeg::{Jpeg, JpegSegment, markers};
use img_parts::png::{Png, PngChunk};
use img_parts::riff::{RiffChunk, RiffContent};
use img_parts::webp::WebP;
use img_parts::{Bytes, ImageEXIF, ImageICC};

use crate::types::ImageMetadata;

const JPEG_XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PNG_XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp\0";
const CHUNK_VP8X: [u8; 4] = *b"VP8X";
const CHUNK_ALPH: [u8; 4] = *b"ALPH";
const CHUNK_VP8L: [u8; 4] = *b"VP8L";
const CHUNK_XMP: [u8; 4] = *b"XMP ";

pub fn parse_exif_orientation(raw_exif: &[u8]) -> u16 {
    let tiff_bytes = raw_exif.strip_prefix(b"Exif\0\0").unwrap_or(raw_exif);
    let Ok(exif) = exif::Reader::new().read_raw(tiff_bytes.to_vec()) else {
        return 1;
    };
    exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|field| field.value.get_uint(0))
        .and_then(|val| u16::try_from(val).ok())
        .filter(|&val| (1..=8).contains(&val))
        .unwrap_or(1)
}

/// Resets the EXIF Orientation tag (0x0112) in IFD0 to 1 in-place on a cloned copy,
/// so physically auto-oriented images do not get rotated a second time when `--metadata`
/// preserves EXIF.
pub fn normalize_exif_orientation(raw_exif: &[u8]) -> Vec<u8> {
    let mut out = raw_exif.to_vec();
    let tiff_offset = if out.starts_with(b"Exif\0\0") { 6 } else { 0 };
    let tiff = &mut out[tiff_offset..];
    if tiff.len() < 8 {
        return out;
    }

    let little_endian = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return out,
    };

    let read_u16 = |slice: &[u8]| -> u16 {
        if little_endian {
            u16::from_le_bytes([slice[0], slice[1]])
        } else {
            u16::from_be_bytes([slice[0], slice[1]])
        }
    };
    let read_u32 = |slice: &[u8]| -> u32 {
        if little_endian {
            u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
        } else {
            u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
        }
    };

    if read_u16(&tiff[2..4]) != 42 {
        return out;
    }
    let ifd0_offset = read_u32(&tiff[4..8]) as usize;
    if ifd0_offset + 2 > tiff.len() {
        return out;
    }

    let entry_count = usize::from(read_u16(&tiff[ifd0_offset..ifd0_offset + 2]));
    let entries_start = ifd0_offset + 2;
    for i in 0..entry_count {
        let entry_pos = entries_start + i * 12;
        if entry_pos + 12 > tiff.len() {
            break;
        }
        let tag = read_u16(&tiff[entry_pos..entry_pos + 2]);
        let field_type = read_u16(&tiff[entry_pos + 2..entry_pos + 4]);
        let count = read_u32(&tiff[entry_pos + 4..entry_pos + 8]);
        // Tag 0x0112 = Orientation, type 3 = SHORT, count 1
        if tag == 0x0112 && field_type == 3 && count == 1 {
            let encoded = if little_endian {
                1u16.to_le_bytes()
            } else {
                1u16.to_be_bytes()
            };
            tiff[entry_pos + 8] = encoded[0];
            tiff[entry_pos + 9] = encoded[1];
            break;
        }
    }

    out
}

pub fn extract_jpeg_metadata(bytes: &[u8]) -> ImageMetadata {
    let Ok(jpeg) = Jpeg::from_bytes(Bytes::copy_from_slice(bytes)) else {
        return ImageMetadata::default();
    };

    let icc = jpeg.icc_profile().map(|b| b.to_vec());
    let exif = jpeg.exif().map(|b| b.to_vec());
    let xmp = jpeg.segments_by_marker(markers::APP1).find_map(|seg| {
        seg.contents()
            .strip_prefix(JPEG_XMP_PREFIX)
            .map(<[u8]>::to_vec)
    });
    let orientation = exif.as_deref().map_or(1, parse_exif_orientation);

    ImageMetadata {
        icc,
        exif,
        xmp,
        orientation,
    }
}

/// Whether `head` has all of a JPEG's segments up to the image data, which is all that
/// `extract_jpeg_metadata` looks at.
pub fn has_whole_jpeg_header(head: &[u8]) -> bool {
    Jpeg::from_bytes(Bytes::copy_from_slice(head)).is_ok_and(|jpeg| {
        let last = jpeg.segments().last();
        last.is_some_and(|segment| segment.marker() == markers::SOS)
    })
}

pub fn inject_jpeg_metadata(encoded: Vec<u8>, meta: &ImageMetadata) -> Vec<u8> {
    if meta.is_empty() {
        return encoded;
    }
    let Ok(mut jpeg) = Jpeg::from_bytes(Bytes::from(encoded.clone())) else {
        return encoded;
    };

    if let Some(icc) = &meta.icc {
        jpeg.set_icc_profile(Some(Bytes::copy_from_slice(icc)));
    }
    if let Some(exif) = &meta.exif {
        jpeg.set_exif(Some(Bytes::copy_from_slice(exif)));
    }
    if let Some(xmp) = &meta.xmp {
        let mut payload = Vec::with_capacity(JPEG_XMP_PREFIX.len() + xmp.len());
        payload.extend_from_slice(JPEG_XMP_PREFIX);
        payload.extend_from_slice(xmp);
        let segment = JpegSegment::new_with_contents(markers::APP1, Bytes::from(payload));
        let insert_idx = jpeg.segments().len().min(1);
        jpeg.segments_mut().insert(insert_idx, segment);
    }

    let mut out = Vec::with_capacity(encoded.len() + 1024);
    if jpeg.encoder().write_to(&mut out).is_ok() {
        out
    } else {
        encoded
    }
}

pub fn extract_png_metadata(bytes: &[u8]) -> ImageMetadata {
    let Ok(png) = Png::from_bytes(Bytes::copy_from_slice(bytes)) else {
        return ImageMetadata::default();
    };

    let icc = png.icc_profile().map(|b| b.to_vec());
    let exif = png.exif().map(|b| b.to_vec());
    let xmp = png.chunks_by_type(*b"iTXt").find_map(|chunk| {
        let data = chunk.contents();
        let rest = data.strip_prefix(PNG_XMP_KEYWORD)?;
        // iTXt format after keyword\0: compression_flag (1), compression_method (1),
        // language_tag\0, translated_keyword\0, text
        if rest.len() < 4 || rest[0] != 0 {
            return None;
        }
        let after_flags = &rest[2..];
        let lang_end = after_flags.iter().position(|&b| b == 0)?;
        let after_lang = &after_flags[lang_end + 1..];
        let trans_end = after_lang.iter().position(|&b| b == 0)?;
        Some(after_lang[trans_end + 1..].to_vec())
    });
    let orientation = exif.as_deref().map_or(1, parse_exif_orientation);

    ImageMetadata {
        icc,
        exif,
        xmp,
        orientation,
    }
}

pub fn inject_png_metadata(encoded: Vec<u8>, meta: &ImageMetadata) -> Vec<u8> {
    if meta.is_empty() {
        return encoded;
    }
    let Ok(mut png) = Png::from_bytes(Bytes::from(encoded.clone())) else {
        return encoded;
    };

    if let Some(icc) = &meta.icc {
        png.set_icc_profile(Some(Bytes::copy_from_slice(icc)));
    }
    if let Some(exif) = &meta.exif {
        png.set_exif(Some(Bytes::copy_from_slice(exif)));
    }
    if let Some(xmp) = &meta.xmp {
        let mut payload = Vec::with_capacity(PNG_XMP_KEYWORD.len() + 4 + xmp.len());
        payload.extend_from_slice(PNG_XMP_KEYWORD);
        // compression_flag=0, compression_method=0, empty language tag\0, empty translated keyword\0
        payload.extend_from_slice(&[0, 0, 0, 0]);
        payload.extend_from_slice(xmp);
        let chunk = PngChunk::new(*b"iTXt", Bytes::from(payload));
        let insert_idx = png
            .chunks()
            .iter()
            .position(|c| c.kind() == *b"IDAT")
            .unwrap_or_else(|| png.chunks().len().saturating_sub(1));
        png.chunks_mut().insert(insert_idx, chunk);
    }

    let mut out = Vec::with_capacity(encoded.len() + 1024);
    if png.encoder().write_to(&mut out).is_ok() {
        out
    } else {
        encoded
    }
}

pub fn extract_webp_metadata(webp: &WebP) -> ImageMetadata {
    let icc = webp.icc_profile().map(|b| b.to_vec());
    let exif = webp.exif().map(|b| b.to_vec());
    let xmp = webp
        .chunk_by_id(CHUNK_XMP)
        .and_then(|chunk| match chunk.content() {
            RiffContent::Data(data) => Some(data.to_vec()),
            RiffContent::List { .. } => None,
        });
    let orientation = exif.as_deref().map_or(1, parse_exif_orientation);

    ImageMetadata {
        icc,
        exif,
        xmp,
        orientation,
    }
}

pub fn inject_webp_metadata(encoded: Vec<u8>, meta: &ImageMetadata) -> Vec<u8> {
    if meta.is_empty() {
        return encoded;
    }
    let Ok(mut webp) = WebP::from_bytes(Bytes::from(encoded.clone())) else {
        return encoded;
    };

    if let Some(icc) = &meta.icc {
        webp.set_icc_profile(Some(Bytes::copy_from_slice(icc)));
    }
    if let Some(exif) = &meta.exif {
        webp.set_exif(Some(Bytes::copy_from_slice(exif)));
    }
    if let Some(xmp) = &meta.xmp {
        ensure_webp_vp8x(&mut webp);
        webp.remove_chunks_by_id(CHUNK_XMP);
        webp.chunks_mut().push(RiffChunk::new(
            CHUNK_XMP,
            RiffContent::Data(Bytes::copy_from_slice(xmp)),
        ));
        if let Some(vp8x) = webp.chunks_mut().iter_mut().find(|c| c.id() == CHUNK_VP8X)
            && let RiffContent::Data(data) = vp8x.content()
            && data.len() >= 10
        {
            let mut updated = data.to_vec();
            // Bit 2 (0x04) in VP8X flags = XMP metadata present
            updated[0] |= 0x04;
            *vp8x.content_mut() = RiffContent::Data(Bytes::from(updated));
        }
    }

    let mut out = Vec::with_capacity(encoded.len() + 1024);
    if webp.encoder().write_to(&mut out).is_ok() {
        out
    } else {
        encoded
    }
}

fn ensure_webp_vp8x(webp: &mut WebP) {
    if webp.has_chunk(CHUNK_VP8X) {
        return;
    }
    let Some((width, height)) = webp.dimensions() else {
        return;
    };
    if width == 0 || height == 0 {
        return;
    }
    let mut flags: u8 = 0;
    if webp.has_chunk(CHUNK_ALPH) {
        flags |= 0x10;
    } else if let Some(vp8l) = webp.chunk_by_id(CHUNK_VP8L)
        && let RiffContent::Data(data) = vp8l.content()
        && data.len() >= 5
        && (data[4] & 0x10) != 0
    {
        flags |= 0x10;
    }

    let w_minus_1 = width - 1;
    let h_minus_1 = height - 1;
    let vp8x = [
        flags,
        0,
        0,
        0,
        (w_minus_1 & 0xFF) as u8,
        ((w_minus_1 >> 8) & 0xFF) as u8,
        ((w_minus_1 >> 16) & 0xFF) as u8,
        (h_minus_1 & 0xFF) as u8,
        ((h_minus_1 >> 8) & 0xFF) as u8,
        ((h_minus_1 >> 16) & 0xFF) as u8,
    ];
    webp.chunks_mut().insert(
        0,
        RiffChunk::new(CHUNK_VP8X, RiffContent::Data(Bytes::copy_from_slice(&vp8x))),
    );
}
