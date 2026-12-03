//! The release thumbnail: a JPEG of at most 256 px on its longest side (SPEC §5), the same bytes on every system.
//!
//! The thumbnail's hash goes into the record, so the same cover must give the same bytes everywhere. Two parts of the
//! image crate do not: its JPEG decoder (zune-jpeg) picks SIMD code by processor, and its Lanczos3 resampling takes
//! its sine from the system's maths library, whose last bit differs between systems. Here a JPEG cover is decoded
//! with zune-jpeg's portable code, and the resampling is the image crate's (the same passes and the same arithmetic in
//! the same order) with a portable sine (libm's `sinf`). PNG decoding and the JPEG encoder use integer arithmetic.

use std::io::Cursor;

use image::{DynamicImage, ImageBuffer, ImageFormat, ImageReader, Limits, Pixel, RgbImage};
use szn_model::Result;

use crate::{enc, invalid};

/// Longest side of a thumbnail.
pub const THUMB_SIDE: u32 = 256;
/// JPEG quality of thumbnails.
pub const THUMB_QUALITY: u8 = 85;
/// Largest cover side read.
const MAX_SIDE: u32 = 20_000;
/// Most bytes a decoded cover may take.
const MAX_ALLOC: u64 = 1 << 30;

/// Makes the thumbnail from a cover image (JPEG or PNG). Transparent parts are put on white.
pub fn thumbnail(image: &[u8]) -> Result<Vec<u8>> {
    let img = decode(image)?;
    let img = if img.width() > THUMB_SIDE || img.height() > THUMB_SIDE { shrink(&img, libm::sinf) } else { img };
    let rgb = on_white(&img);
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, THUMB_QUALITY)
        .encode_image(&rgb)
        .map_err(|e| enc(format!("JPEG encoder: {e}")))?;
    Ok(out)
}

fn decode(image: &[u8]) -> Result<DynamicImage> {
    let mut reader =
        ImageReader::new(Cursor::new(image)).with_guessed_format().map_err(|e| invalid(format!("image: {e}")))?;
    if reader.format() == Some(ImageFormat::Jpeg) {
        return decode_jpeg(image);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|e| invalid(format!("image: {e}")))
}

/// Decodes a JPEG as the image crate does (the same options and output colours), with the decoder's portable code.
fn decode_jpeg(data: &[u8]) -> Result<DynamicImage> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let bad = |e: zune_jpeg::errors::DecodeErrors| invalid(format!("image: {e}"));
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize)
        .set_use_unsafe(false);
    let mut headers = JpegDecoder::new_with_options(ZCursor::new(data), options);
    headers.decode_headers().map_err(bad)?;
    let (w, h) = headers.dimensions().ok_or_else(|| invalid("image: no JPEG headers"))?;
    let colours = match headers.input_colorspace().ok_or_else(|| invalid("image: no JPEG headers"))? {
        c @ (ColorSpace::RGB | ColorSpace::RGBA | ColorSpace::Luma | ColorSpace::LumaA) => c,
        _ => ColorSpace::RGB,
    };
    if w as u64 * h as u64 * colours.num_components() as u64 > MAX_ALLOC {
        return Err(invalid("image: too large"));
    }
    // The functions (portable or SIMD) are picked when the decoder is made, so it is made with every option.
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options.jpeg_set_out_colorspace(colours));
    let pixels = decoder.decode().map_err(bad)?;
    let (w, h) = (w as u32, h as u32);
    let img = match colours {
        ColorSpace::RGB => ImageBuffer::from_raw(w, h, pixels).map(DynamicImage::ImageRgb8),
        ColorSpace::RGBA => ImageBuffer::from_raw(w, h, pixels).map(DynamicImage::ImageRgba8),
        ColorSpace::Luma => ImageBuffer::from_raw(w, h, pixels).map(DynamicImage::ImageLuma8),
        ColorSpace::LumaA => ImageBuffer::from_raw(w, h, pixels).map(DynamicImage::ImageLumaA8),
        _ => None,
    };
    img.ok_or_else(|| invalid("image: the JPEG decoder gave the wrong size"))
}

/// `img` scaled to fit in a square of [`THUMB_SIDE`], as `DynamicImage::resize` with Lanczos3 does it, with `sin`.
fn shrink(img: &DynamicImage, sin: fn(f32) -> f32) -> DynamicImage {
    let (w, h) = fit(img.width(), img.height());
    if w == 0 || h == 0 || (w, h) == (img.width(), img.height()) {
        return img.clone();
    }
    match img {
        DynamicImage::ImageLuma8(b) => DynamicImage::ImageLuma8(lanczos3(b, w, h, sin)),
        DynamicImage::ImageLumaA8(b) => DynamicImage::ImageLumaA8(lanczos3(b, w, h, sin)),
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(lanczos3(b, w, h, sin)),
        DynamicImage::ImageRgba8(b) => DynamicImage::ImageRgba8(lanczos3(b, w, h, sin)),
        DynamicImage::ImageLuma16(b) => DynamicImage::ImageLuma16(lanczos3(b, w, h, sin)),
        DynamicImage::ImageLumaA16(b) => DynamicImage::ImageLumaA16(lanczos3(b, w, h, sin)),
        DynamicImage::ImageRgb16(b) => DynamicImage::ImageRgb16(lanczos3(b, w, h, sin)),
        DynamicImage::ImageRgba16(b) => DynamicImage::ImageRgba16(lanczos3(b, w, h, sin)),
        // Not made by the JPEG and PNG decoders.
        other => DynamicImage::ImageRgba16(lanczos3(&other.to_rgba16(), w, h, sin)),
    }
}

/// The size of a `width` × `height` image scaled to fit in a square of [`THUMB_SIDE`] (the image crate's
/// `resize_dimensions`).
fn fit(width: u32, height: u32) -> (u32, u32) {
    let side = f64::from(THUMB_SIDE);
    let ratio = f64::min(side / f64::from(width), side / f64::from(height));
    let w = ((f64::from(width) * ratio).round() as u64).max(1);
    let h = ((f64::from(height) * ratio).round() as u64).max(1);
    (w as u32, h as u32)
}

/// A channel value of 8 or 16 bits.
trait Channel: Copy + 'static {
    const TOP: f32;
    fn to_f32(self) -> f32;
    /// The value nearest to `v`, clamped to the channel's range.
    fn nearest(v: f32) -> Self;
}

impl Channel for u8 {
    const TOP: f32 = 255.0;
    fn to_f32(self) -> f32 {
        f32::from(self)
    }
    fn nearest(v: f32) -> Self {
        clamp(v, Self::TOP).round() as u8
    }
}

impl Channel for u16 {
    const TOP: f32 = 65535.0;
    fn to_f32(self) -> f32 {
        f32::from(self)
    }
    fn nearest(v: f32) -> Self {
        clamp(v, Self::TOP).round() as u16
    }
}

/// The image crate's `clamp` (a NaN stays a NaN).
fn clamp(v: f32, max: f32) -> f32 {
    if v < 0.0 {
        0.0
    } else if v > max {
        max
    } else {
        v
    }
}

/// The image crate's `imageops::resize` with `FilterType::Lanczos3`: a vertical pass into `f32` values, then a
/// horizontal one rounded to the nearest channel value. Each channel is computed alone, with the same operations in
/// the same order as there.
fn lanczos3<P>(
    src: &ImageBuffer<P, Vec<P::Subpixel>>,
    nw: u32,
    nh: u32,
    sin: fn(f32) -> f32,
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: Pixel + 'static,
    P::Subpixel: Channel,
{
    let (w, h) = src.dimensions();
    let n = usize::from(P::CHANNEL_COUNT);
    let (wu, nwu) = (w as usize, nw as usize);
    let raw = src.as_raw();
    let mut tmp = vec![0f32; wu * nh as usize * n];
    for y in 0..nh {
        let (top, ws) = weights(h, nh, y, sin);
        for x in 0..wu {
            for c in 0..n {
                let mut t = 0f32;
                for (i, wt) in ws.iter().enumerate() {
                    t += raw[((top + i) * wu + x) * n + c].to_f32() * wt;
                }
                tmp[(y as usize * wu + x) * n + c] = t;
            }
        }
    }
    let mut out = vec![P::Subpixel::nearest(0.0); nwu * nh as usize * n];
    for x in 0..nw {
        let (left, ws) = weights(w, nw, x, sin);
        for y in 0..nh as usize {
            for c in 0..n {
                let mut t = 0f32;
                for (i, wt) in ws.iter().enumerate() {
                    t += tmp[(y * wu + left + i) * n + c] * wt;
                }
                out[(y * nwu + x as usize) * n + c] = P::Subpixel::nearest(t);
            }
        }
    }
    ImageBuffer::from_raw(nw, nh, out).expect("sized for the image")
}

/// The first source pixel and the normalised weights of output pixel `out` when `len` pixels become `new` (the
/// image crate's `vertical_sample` and `horizontal_sample`).
fn weights(len: u32, new: u32, out: u32, sin: fn(f32) -> f32) -> (usize, Vec<f32>) {
    let ratio = len as f32 / new as f32;
    let sratio = if ratio < 1.0 { 1.0 } else { ratio };
    let support = 3.0 * sratio;
    let input = (out as f32 + 0.5) * ratio;
    let first = ((input - support).floor() as i64).clamp(0, i64::from(len) - 1);
    let end = ((input + support).ceil() as i64).clamp(first + 1, i64::from(len));
    let input = input - 0.5;
    let mut ws = Vec::with_capacity((end - first) as usize);
    let mut sum = 0.0;
    for i in first..end {
        let w = lanczos3_kernel((i as f32 - input) / sratio, sin);
        ws.push(w);
        sum += w;
    }
    for w in &mut ws {
        *w /= sum;
    }
    (first as usize, ws)
}

/// Lanczos with a window of 3, as the image crate computes it.
fn lanczos3_kernel(x: f32, sin: fn(f32) -> f32) -> f32 {
    let sinc = |t: f32| {
        let a = t * std::f32::consts::PI;
        if t == 0.0 { 1.0 } else { sin(a) / a }
    };
    if x.abs() < 3.0 { sinc(x) * sinc(x / 3.0) } else { 0.0 }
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
    use image::imageops::FilterType;
    use image::{GrayAlphaImage, Rgb, Rgba, RgbaImage};

    use super::*;

    fn png(img: DynamicImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
        out
    }

    fn jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(img).unwrap();
        out
    }

    /// Something to look at, with edges and gradients, from integer arithmetic only.
    fn picture(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let ring = ((x as i64 - 300).pow(2) + (y as i64 - 200).pow(2)) / 1500 % 2;
            Rgb([(x * 255 / w) as u8, (y * 7 % 256) as u8, if ring == 0 { 30 } else { 220 }])
        })
    }

    #[test]
    fn sizes() {
        let t = thumbnail(&png(DynamicImage::ImageRgb8(picture(1000, 600)))).unwrap();
        let back = image::load_from_memory(&t).unwrap();
        assert_eq!((back.width(), back.height()), (256, 154));
        assert!(t.starts_with(&[0xff, 0xd8]));
        let small = RgbImage::from_pixel(100, 50, Rgb([1, 2, 3]));
        let back = image::load_from_memory(&thumbnail(&png(DynamicImage::ImageRgb8(small))).unwrap()).unwrap();
        assert_eq!((back.width(), back.height()), (100, 50));
        assert!(thumbnail(b"not an image").is_err());
    }

    /// With the system's sine, the resampling gives exactly what the image crate gives, for every kind of pixel.
    #[test]
    fn resampling_is_the_image_crates() {
        let rgb = picture(613, 401);
        let rgba =
            RgbaImage::from_fn(300, 1000, |x, y| Rgba([(x % 256) as u8, (y % 251) as u8, 9, (x * y % 256) as u8]));
        let la = GrayAlphaImage::from_fn(257, 1, |x, _| image::LumaA([(x % 256) as u8, 200]));
        let images = [
            DynamicImage::ImageRgb8(rgb.clone()),
            DynamicImage::ImageRgba8(rgba),
            DynamicImage::ImageLumaA8(la),
            DynamicImage::ImageLuma8(DynamicImage::ImageRgb8(rgb.clone()).to_luma8()),
            DynamicImage::ImageRgb16(DynamicImage::ImageRgb8(rgb).to_rgb16()),
        ];
        for img in images {
            let ours = shrink(&img, f32::sin);
            let theirs = img.resize(THUMB_SIDE, THUMB_SIDE, FilterType::Lanczos3);
            assert_eq!((ours.width(), ours.height()), (theirs.width(), theirs.height()));
            assert_eq!(ours.color(), theirs.color());
            assert!(ours.as_bytes() == theirs.as_bytes(), "{:?} {}x{}", img.color(), img.width(), img.height());
        }
    }

    /// The JPEG decoder's portable code gives the image crate's pixels (here, where the crate uses SIMD code).
    #[test]
    fn jpeg_decoding_is_the_image_crates() {
        for quality in [60, 85, 100] {
            let j = jpeg(&picture(640, 480), quality);
            assert_eq!(decode_jpeg(&j).unwrap(), image::load_from_memory(&j).unwrap());
        }
        let grey = DynamicImage::ImageRgb8(picture(320, 200)).to_luma8();
        let mut j = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut j).encode_image(&grey).unwrap();
        assert_eq!(decode_jpeg(&j).unwrap(), image::load_from_memory(&j).unwrap());
    }

    /// The same thumbnails on every system: these hashes are checked on Linux, Windows and macOS.
    #[test]
    fn same_bytes_everywhere() {
        let hash = |b: &[u8]| blake3::hash(b).to_hex().to_string();
        let big = picture(1200, 900);
        let see_through = RgbaImage::from_fn(700, 1000, |x, y| {
            Rgba([(y * 255 / 1000) as u8, (x * 3 % 256) as u8, 128, ((x + y) % 256) as u8])
        });
        let cases = [
            ("jpeg", thumbnail(&jpeg(&big, 92)).unwrap()),
            ("png", thumbnail(&png(DynamicImage::ImageRgb8(big.clone()))).unwrap()),
            ("png16", thumbnail(&png(DynamicImage::ImageRgb16(DynamicImage::ImageRgb8(big).to_rgb16()))).unwrap()),
            ("rgba", thumbnail(&png(DynamicImage::ImageRgba8(see_through))).unwrap()),
        ];
        let got: Vec<(&str, String)> = cases.iter().map(|(k, t)| (*k, hash(t))).collect();
        let want = [
            ("jpeg", "d63a506636ba42abc827a2e1aa6928087c0ccfd60764d65c6d0994dcbb0959a0"),
            ("png", "04cc126aeaf258490a179a15d0e90200004d3bb7ac2eae298f7705104b29e5ff"),
            ("png16", "04cc126aeaf258490a179a15d0e90200004d3bb7ac2eae298f7705104b29e5ff"),
            ("rgba", "1ab998b66250aaa91876deba1a2d8472992818702623b971f038b58a845ded4b"),
        ];
        assert_eq!(got, want.map(|(k, v)| (k, v.to_owned())));
    }
}
