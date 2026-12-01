//! The release thumbnail: a JPEG of at most 256 px on its longest side (SPEC §5).

use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, Limits, RgbImage};
use szn_model::Result;

use crate::{enc, invalid};

/// Longest side of a thumbnail.
pub const THUMB_SIDE: u32 = 256;
/// JPEG quality of thumbnails.
pub const THUMB_QUALITY: u8 = 85;

/// Makes the thumbnail from a cover image (JPEG or PNG). Transparent parts are put on white.
pub fn thumbnail(image: &[u8]) -> Result<Vec<u8>> {
    let mut reader =
        ImageReader::new(Cursor::new(image)).with_guessed_format().map_err(|e| invalid(format!("image: {e}")))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| invalid(format!("image: {e}")))?;
    let img = if img.width() > THUMB_SIDE || img.height() > THUMB_SIDE {
        img.resize(THUMB_SIDE, THUMB_SIDE, FilterType::Lanczos3)
    } else {
        img
    };
    let rgb = on_white(&img);
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, THUMB_QUALITY)
        .encode_image(&rgb)
        .map_err(|e| enc(format!("JPEG encoder: {e}")))?;
    Ok(out)
}

fn on_white(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = u32::from(p[3]);
        let mix = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let img = RgbImage::from_fn(1000, 600, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        let mut png = Vec::new();
        DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let t = thumbnail(&png).unwrap();
        let back = image::load_from_memory(&t).unwrap();
        assert_eq!((back.width(), back.height()), (256, 154));
        assert!(t.starts_with(&[0xff, 0xd8]));
        let small = RgbImage::from_pixel(100, 50, image::Rgb([1, 2, 3]));
        let mut png = Vec::new();
        DynamicImage::ImageRgb8(small).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let back = image::load_from_memory(&thumbnail(&png).unwrap()).unwrap();
        assert_eq!((back.width(), back.height()), (100, 50));
        assert!(thumbnail(b"not an image").is_err());
    }
}
