//! Strip metadata and bound the pixels and bytes shared with other players.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, ImageReader, Limits};

fn reader(bytes: &[u8], max_bytes: usize, max_edge: u32) -> Option<ImageReader<Cursor<&[u8]>>> {
    if bytes.len() > max_bytes || !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(8 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    reader.limits(limits);
    Some(reader)
}

/// Check a JPEG's byte length and declared dimensions without decoding pixels.
/// This does not sanitize an upload. Use [`raster`] before storing or sharing it.
#[must_use]
pub fn bounded_jpeg(bytes: &[u8], max_bytes: usize, max_edge: u32) -> bool {
    reader(bytes, max_bytes, max_edge)
        .and_then(|reader| reader.into_dimensions().ok())
        .is_some_and(|(width, height)| width.min(height) > 0 && width.max(height) <= max_edge)
}

/// Decode a JPEG within the caller's input bounds and return only re-encoded pixels.
/// Run on a bounded blocking worker, not a request executor or the shard writer.
#[must_use]
pub fn raster(bytes: &[u8], max_bytes: usize, max_edge: u32) -> Option<Vec<u8>> {
    let image = reader(bytes, max_bytes, max_edge)?.decode().ok()?;
    let pixels = if image.width().max(image.height()) > 640 {
        image.thumbnail(640, 640)
    } else {
        image
    }
    .into_rgb8();
    let mut output = Vec::new();
    for quality in [85, 65] {
        output.clear();
        JpegEncoder::new_with_quality(&mut output, quality)
            .encode_image(&pixels)
            .ok()?;
        if output.len() <= max_bytes {
            return Some(output);
        }
    }
    None
}
