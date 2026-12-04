//! Pictures: covers, scans and avatars, fetched only through the daemon's `/api/image/<hash>` (which sends only JPEG
//! and PNG), decoded here by the `image` crate's JPEG and PNG decoders alone (never Qt's image plugins, so never
//! SVG), with size and allocation limits, scaled for the screen, and painted by the `Picture` QML item.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qpainter.h");
        type QPainter = cxx_qt_lib::QPainter;
        include!("cxx-qt-lib/qsizef.h");
        type QSizeF = cxx_qt_lib::QSizeF;
    }

    extern "C++Qt" {
        include!(<QtQuick/QQuickPaintedItem>);
        #[qobject]
        type QQuickPaintedItem;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = QQuickPaintedItem]
        #[qproperty(QString, blob)]
        #[qproperty(i32, pw)]
        #[qproperty(i32, ph)]
        #[qproperty(bool, fill)]
        #[qproperty(bool, round)]
        #[qproperty(QString, status)]
        type Picture = super::PictureRust;

        /// Loads the picture again (after its file was fetched).
        #[qinvokable]
        fn reload(self: Pin<&mut Picture>);
    }

    unsafe extern "RustQt" {
        #[cxx_override]
        unsafe fn paint(self: Pin<&mut Picture>, painter: *mut QPainter);
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn size(self: &Picture) -> QSizeF;
        #[inherit]
        fn update(self: Pin<&mut Picture>);
    }

    impl cxx_qt::Threading for Picture {}
    impl cxx_qt::Initialize for Picture {}
}

use std::collections::VecDeque;
use std::io::Cursor;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Result, anyhow, bail};
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QImage, QPainterRenderHint, QRect, QString};
use image::{DynamicImage, ImageDecoder, Limits, RgbaImage};

/// The largest picture fetched.
const MAX_BYTES: u64 = 64 << 20;
/// The largest width or height decoded.
const MAX_SIDE: u32 = 12_000;
/// The most memory one decode may allocate.
const MAX_ALLOC: u64 = 400 << 20;
/// Memory for decoded pictures kept for rescaling.
const DECODED_BUDGET: usize = 256 << 20;
/// Memory for scaled pictures kept for painting again.
const SCALED_BUDGET: usize = 96 << 20;

/// The Rust side of `Picture`.
#[derive(Default)]
pub struct PictureRust {
    blob: QString,
    pw: i32,
    ph: i32,
    fill: bool,
    /// Cut to a circle (avatars).
    round: bool,
    status: QString,
    image: Option<QImage>,
    /// Which request the image answers; later answers to older requests are dropped.
    asked: u64,
}

/// What a picture is asked for: a blob at a size in device pixels, filled (cropped) or fitted, square or round.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Want {
    blob: String,
    w: u32,
    h: u32,
    fill: bool,
    round: bool,
}

impl qobject::Picture {
    fn reload(self: Pin<&mut Self>) {
        let blob = self.blob().to_string();
        cache().forget(&blob);
        self.load();
    }

    fn load(mut self: Pin<&mut Self>) {
        let blob = self.blob().to_string();
        let (w, h) = ((*self.pw()).max(0) as u32, (*self.ph()).max(0) as u32);
        let fill = *self.fill();
        let round = *self.round();
        let seq = {
            let mut r = self.as_mut().rust_mut();
            r.asked += 1;
            r.asked
        };
        if !valid_hash(&blob) || w == 0 || h == 0 {
            self.as_mut().rust_mut().image = None;
            let status = if valid_hash(&blob) { "" } else { "none" };
            self.as_mut().set_status(QString::from(status));
            self.update();
            return;
        }
        let want = Want { blob, w: w.min(4096), h: h.min(4096), fill, round };
        if let Some(img) = cache().scaled(&want) {
            self.as_mut().rust_mut().image = Some(QImage::from((*img).clone()));
            self.as_mut().set_status(QString::from("ready"));
            self.update();
            return;
        }
        if self.status().to_string() != "ready" {
            self.as_mut().set_status(QString::from("loading"));
        }
        let thread = self.qt_thread();
        run(move || {
            let result = cache().get(&want);
            let _ = thread.queue(move |mut p| {
                if p.rust().asked != seq {
                    return;
                }
                match result {
                    Ok(img) => {
                        p.as_mut().rust_mut().image = Some(QImage::from((*img).clone()));
                        p.as_mut().set_status(QString::from("ready"));
                    }
                    Err(_) => {
                        p.as_mut().rust_mut().image = None;
                        p.as_mut().set_status(QString::from("error"));
                    }
                }
                p.update();
            });
        });
    }

    unsafe fn paint(self: Pin<&mut Self>, painter: *mut cxx_qt_lib::QPainter) {
        let Some(img) = self.rust().image.as_ref() else {
            return;
        };
        // SAFETY: Qt hands paint() a valid painter that lives until it returns, and nothing else uses it meanwhile.
        let Some(painter) = (unsafe { painter.as_mut() }) else {
            return;
        };
        // SAFETY: the painter is not moved while pinned; it is only used through this pin in this call.
        let mut painter = unsafe { Pin::new_unchecked(painter) };
        let size = self.size();
        let (iw, ih) = (img.width() as f64, img.height() as f64);
        let (sw, sh) = (size.width(), size.height());
        if iw <= 0.0 || ih <= 0.0 || sw <= 0.0 || sh <= 0.0 {
            return;
        }
        // Fitted pictures keep their shape, centred; filled ones were cropped to the item's shape already.
        let (w, h) = if *self.fill() {
            (sw, sh)
        } else {
            let k = (sw / iw).min(sh / ih);
            (iw * k, ih * k)
        };
        let rect = QRect::new(
            ((sw - w) / 2.0).round() as i32,
            ((sh - h) / 2.0).round() as i32,
            w.round() as i32,
            h.round() as i32,
        );
        painter.as_mut().set_render_hint(QPainterRenderHint::SmoothPixmapTransform, true);
        painter.as_mut().draw_image(&rect, img);
    }
}

impl cxx_qt::Initialize for qobject::Picture {
    fn initialize(mut self: Pin<&mut Self>) {
        self.as_mut().on_blob_changed(|p| p.load()).release();
        self.as_mut().on_pw_changed(|p| p.load()).release();
        self.as_mut().on_ph_changed(|p| p.load()).release();
        self.as_mut().on_fill_changed(|p| p.load()).release();
        self.as_mut().on_round_changed(|p| p.load()).release();
    }
}

/// A full BLAKE3 hash in lower-case hex.
fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Decoded and scaled pictures, kept within memory budgets (oldest out first).
struct Cache {
    decoded: Mutex<Lru<String>>,
    scaled: Mutex<Lru<Want>>,
    /// Blobs that are not pictures (415) or did not decode: not asked again until reloaded.
    bad: Mutex<Vec<String>>,
}

struct Lru<K> {
    items: VecDeque<(K, Arc<RgbaImage>)>,
    bytes: usize,
    budget: usize,
}

impl<K: PartialEq> Lru<K> {
    fn new(budget: usize) -> Self {
        Self { items: VecDeque::new(), bytes: 0, budget }
    }

    fn get(&mut self, k: &K) -> Option<Arc<RgbaImage>> {
        let i = self.items.iter().position(|(x, _)| x == k)?;
        let item = self.items.remove(i)?;
        let img = item.1.clone();
        self.items.push_back(item);
        Some(img)
    }

    fn put(&mut self, k: K, img: Arc<RgbaImage>) {
        if let Some(i) = self.items.iter().position(|(x, _)| *x == k)
            && let Some((_, old)) = self.items.remove(i)
        {
            self.bytes -= old.as_raw().len();
        }
        self.bytes += img.as_raw().len();
        self.items.push_back((k, img));
        while self.bytes > self.budget && self.items.len() > 1 {
            if let Some((_, old)) = self.items.pop_front() {
                self.bytes -= old.as_raw().len();
            }
        }
    }

    fn remove_where(&mut self, f: impl Fn(&K) -> bool) {
        let before = std::mem::take(&mut self.items);
        for (k, img) in before {
            if f(&k) {
                self.bytes -= img.as_raw().len();
            } else {
                self.items.push_back((k, img));
            }
        }
    }
}

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Cache {
        decoded: Mutex::new(Lru::new(DECODED_BUDGET)),
        scaled: Mutex::new(Lru::new(SCALED_BUDGET)),
        bad: Mutex::new(Vec::new()),
    })
}

impl Cache {
    fn scaled(&self, want: &Want) -> Option<Arc<RgbaImage>> {
        self.scaled.lock().unwrap_or_else(|e| e.into_inner()).get(want)
    }

    fn forget(&self, blob: &str) {
        self.bad.lock().unwrap_or_else(|e| e.into_inner()).retain(|b| b != blob);
        self.decoded.lock().unwrap_or_else(|e| e.into_inner()).remove_where(|k| k == blob);
        self.scaled.lock().unwrap_or_else(|e| e.into_inner()).remove_where(|k| k.blob == blob);
    }

    /// The picture at the size wanted: scaled from a decoded copy, fetched and decoded first when needed.
    fn get(&self, want: &Want) -> Result<Arc<RgbaImage>> {
        if let Some(img) = self.scaled(want) {
            return Ok(img);
        }
        if self.bad.lock().unwrap_or_else(|e| e.into_inner()).contains(&want.blob) {
            bail!("not a picture");
        }
        let decoded = self.decoded.lock().unwrap_or_else(|e| e.into_inner()).get(&want.blob);
        let decoded = match decoded {
            Some(d) => d,
            None => {
                let d = match fetch(&want.blob) {
                    Ok(d) => Arc::new(d),
                    Err(Fetch::Bad(e)) => {
                        self.bad.lock().unwrap_or_else(|e| e.into_inner()).push(want.blob.clone());
                        return Err(e);
                    }
                    Err(Fetch::Later(e)) => return Err(e),
                };
                self.decoded.lock().unwrap_or_else(|e| e.into_inner()).put(want.blob.clone(), d.clone());
                d
            }
        };
        let mut img = scale(&decoded, want.w, want.h, want.fill);
        if want.round {
            circle(&mut img);
        }
        let img = Arc::new(img);
        self.scaled.lock().unwrap_or_else(|e| e.into_inner()).put(want.clone(), img.clone());
        Ok(img)
    }
}

enum Fetch {
    /// Not a picture: do not ask again.
    Bad(anyhow::Error),
    /// Not there yet, or the node did not answer.
    Later(anyhow::Error),
}

fn fetch(blob: &str) -> Result<RgbaImage, Fetch> {
    let (status, bytes) = crate::conn().bytes(&format!("/api/image/{blob}"), MAX_BYTES).map_err(Fetch::Later)?;
    match status {
        200 => decode(&bytes).map_err(Fetch::Bad),
        415 => Err(Fetch::Bad(anyhow!("not a JPEG or PNG"))),
        s => Err(Fetch::Later(anyhow!("the node answered {s}"))),
    }
}

/// Decodes a JPEG or PNG (by its first bytes; anything else is refused) within the size and allocation limits.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let img = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let mut d = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes))?;
        d.set_limits(limits.clone())?;
        check_size(d.dimensions())?;
        DynamicImage::from_decoder(d)?
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut d = image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), limits.clone())?;
        d.set_limits(limits)?;
        check_size(d.dimensions())?;
        DynamicImage::from_decoder(d)?
    } else {
        bail!("not a JPEG or PNG");
    };
    Ok(img.to_rgba8())
}

/// Refuses pictures whose RGBA copy would not fit the allocation limit.
fn check_size((w, h): (u32, u32)) -> Result<()> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) * 4 > MAX_ALLOC / 2 {
        bail!("picture too large: {w}×{h}");
    }
    Ok(())
}

/// Scales to `w`×`h` device pixels: cropped to that shape when filling, else fitted inside it (never enlarged
/// beyond twice its size, to stay sharp).
pub fn scale(img: &RgbaImage, w: u32, h: u32, fill: bool) -> RgbaImage {
    let (iw, ih) = img.dimensions();
    if fill {
        // Crop the centre to the target's shape, then scale.
        let target = f64::from(w) / f64::from(h);
        let (cw, ch) = if f64::from(iw) / f64::from(ih) > target {
            (((f64::from(ih) * target).round() as u32).clamp(1, iw), ih)
        } else {
            (iw, ((f64::from(iw) / target).round() as u32).clamp(1, ih))
        };
        let crop = image::imageops::crop_imm(img, (iw - cw) / 2, (ih - ch) / 2, cw, ch).to_image();
        resize(&crop, w, h)
    } else {
        let k = (f64::from(w) / f64::from(iw)).min(f64::from(h) / f64::from(ih)).min(2.0);
        let (tw, th) = (((f64::from(iw) * k).round() as u32).max(1), ((f64::from(ih) * k).round() as u32).max(1));
        if (tw, th) == (iw, ih) { img.clone() } else { resize(img, tw, th) }
    }
}

/// Makes what lies outside the largest centred circle transparent, with a soft edge one pixel wide.
pub fn circle(img: &mut RgbaImage) {
    let (w, h) = img.dimensions();
    let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
    let r = cx.min(cy);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let d = ((f64::from(x) + 0.5 - cx).powi(2) + (f64::from(y) + 0.5 - cy).powi(2)).sqrt();
        let k = (r - d + 0.5).clamp(0.0, 1.0);
        p.0[3] = (f64::from(p.0[3]) * k).round() as u8;
    }
}

fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if w < img.width() && h < img.height() {
        // Downscaling: area averaging, sharp and quick.
        image::imageops::thumbnail(img, w, h)
    } else {
        image::imageops::resize(img, w, h, image::imageops::FilterType::CatmullRom)
    }
}

/// A few threads for fetching and decoding pictures.
fn run(f: impl FnOnce() + Send + 'static) {
    use std::sync::mpsc::{Sender, channel};
    type Job = Box<dyn FnOnce() + Send>;
    static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..3 {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("szn-picture-{i}")).spawn(move || {
                loop {
                    let job = match rx.lock() {
                        Ok(r) => r.recv(),
                        Err(_) => return,
                    };
                    match job {
                        Ok(job) => job(),
                        Err(_) => return,
                    }
                }
            });
        }
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(Box::new(f));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn decodes_png_and_jpeg_only() {
        assert_eq!(decode(&png(3, 2)).unwrap().dimensions(), (3, 2));
        let mut jpg = Vec::new();
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([200, 0, 0])))
            .write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(decode(&jpg).unwrap().dimensions(), (4, 4));
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><rect/></svg>"#;
        assert!(decode(svg).is_err());
        assert!(decode(b"<html><script>alert('png')</script></html>").is_err());
        assert!(decode(b"GIF89a\x01\x00\x01\x00").is_err());
        // A PNG header with the rest cut off.
        assert!(decode(&png(3, 2)[..20]).is_err());
    }

    #[test]
    fn refuses_huge_pictures() {
        // A PNG claiming 20000×20000 pixels: refused from its header, before any allocation.
        let mut p = png(1, 1);
        p[16..20].copy_from_slice(&20_000u32.to_be_bytes());
        p[20..24].copy_from_slice(&20_000u32.to_be_bytes());
        assert!(decode(&p).is_err());
    }

    #[test]
    fn scales_filled_and_fitted() {
        let img = RgbaImage::from_pixel(400, 200, image::Rgba([1, 2, 3, 255]));
        assert_eq!(scale(&img, 100, 100, true).dimensions(), (100, 100));
        assert_eq!(scale(&img, 100, 100, false).dimensions(), (100, 50));
        assert_eq!(scale(&img, 2000, 2000, false).dimensions(), (800, 400));
        let mut round = RgbaImage::from_pixel(20, 20, image::Rgba([10, 20, 30, 255]));
        circle(&mut round);
        assert_eq!(round.get_pixel(0, 0).0[3], 0);
        assert_eq!(round.get_pixel(10, 10).0[3], 255);
    }
}
