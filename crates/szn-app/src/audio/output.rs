//! Where samples go: the default audio device through cpal (ALSA, which PipeWire and PulseAudio serve, on Linux;
//! WASAPI on Windows; CoreAudio on macOS), or a null sink that takes them at real time when there is no device, so
//! the position moves all the same.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize, SupportedStreamConfig};

use super::ring::{Consumer, Ring};

/// Seconds of samples between the engine and the output.
pub const RING_SECS: f64 = 2.0;
/// A device whose callback has not run for this long while playing is taken for gone.
pub const STALL_MS: u64 = 2500;

/// Which output the engine uses.
#[derive(Clone)]
pub enum Choice {
    /// The default audio device, else the null sink.
    Device,
    /// The null sink only.
    Null(NullOpts),
}

/// How the null sink takes samples.
#[derive(Clone)]
pub struct NullOpts {
    /// 1 is real time (tests may go faster).
    pub speed: f64,
    /// Its rate, else the track's.
    pub rate: Option<u32>,
    pub channels: usize,
    /// Where the samples taken go, when kept (tests).
    pub record: Option<Arc<Mutex<Vec<f32>>>>,
    /// Tests: the sink stands for a device, which goes away when this is set (1: it says it failed and stops; 2: it
    /// stops calling for samples).
    #[cfg(test)]
    pub fake_device: Option<Arc<AtomicU8>>,
}

impl Default for NullOpts {
    fn default() -> Self {
        Self {
            speed: 1.0,
            rate: None,
            channels: 2,
            record: None,
            #[cfg(test)]
            fake_device: None,
        }
    }
}

/// A fake device's switch (see `NullOpts::fake_device`) and its failed flag.
type Gone = (Arc<AtomicU8>, Arc<AtomicBool>);

/// The output to use: the null sink when `SZN_AUDIO_OUTPUT` is `none` (tests, CI), else the default device.
pub fn choice() -> Choice {
    match std::env::var("SZN_AUDIO_OUTPUT").as_deref() {
        Ok("none") => Choice::Null(NullOpts::default()),
        _ => Choice::Device,
    }
}

/// An open output.
pub struct Output {
    pub ring: Arc<Ring>,
    /// The device's name (empty for the null sink).
    pub name: String,
    kind: Kind,
    failed: Arc<AtomicBool>,
}

enum Kind {
    Device(Option<cpal::Stream>),
    #[cfg(test)]
    Fake {
        _sink: NullSink,
    },
    /// Kept for its thread, which stops when it is dropped.
    Null {
        _sink: NullSink,
    },
}

impl Output {
    /// Opens the output for a track at `rate`: the default device (at that rate when it takes it) unless
    /// `device` is false, else the null sink.
    pub fn open(choice: &Choice, rate: u32, device: bool) -> Output {
        if device && let Some(o) = Self::device(choice, rate) {
            return o;
        }
        let null = match choice {
            Choice::Null(o) => o.clone(),
            Choice::Device => NullOpts::default(),
        };
        let ring = Arc::new(Ring::new(null.rate.unwrap_or(rate), null.channels.max(1), RING_SECS));
        Self::null(ring, &null)
    }

    /// The default device for a track at `rate`, when it opens (none with the null sink chosen).
    pub fn device(choice: &Choice, rate: u32) -> Option<Output> {
        match choice {
            #[cfg(test)]
            Choice::Null(o @ NullOpts { fake_device: Some(gone), .. }) => {
                Some(Self::fake_device(rate, o, gone.clone()))
            }
            Choice::Null(_) => None,
            Choice::Device => open_device(rate).ok(),
        }
    }

    fn null(ring: Arc<Ring>, o: &NullOpts) -> Output {
        let sink = NullSink::start(ring.clone(), o.speed, o.record.clone(), None);
        Output { ring, name: String::new(), kind: Kind::Null { _sink: sink }, failed: Arc::new(AtomicBool::new(false)) }
    }

    #[cfg(test)]
    fn fake_device(rate: u32, o: &NullOpts, gone: Arc<AtomicU8>) -> Output {
        let ring = Arc::new(Ring::new(o.rate.unwrap_or(rate), o.channels.max(1), RING_SECS));
        let failed = Arc::new(AtomicBool::new(false));
        let sink = NullSink::start(ring.clone(), o.speed, o.record.clone(), Some((gone, failed.clone())));
        Output { ring, name: "Test device".into(), kind: Kind::Fake { _sink: sink }, failed }
    }

    /// Whether samples go to a device.
    pub fn is_device(&self) -> bool {
        match self.kind {
            Kind::Device(_) => true,
            #[cfg(test)]
            Kind::Fake { .. } => true,
            Kind::Null { .. } => false,
        }
    }

    /// Whether the device failed: it said so, or it stopped calling for samples while it should.
    pub fn failed(&self, running: bool) -> bool {
        self.is_device() && (self.failed.load(Ordering::Relaxed) || (running && self.ring.since_fill_ms() > STALL_MS))
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Kind::Device(s) = &mut self.kind
            && let Some(stream) = s.take()
        {
            // A device that went away may block when its stream is closed: not on the engine's thread.
            let _ = std::thread::Builder::new().name("szn-audio-close".into()).spawn(move || drop(stream));
        }
    }
}

/// The default device's name, when there is one that can play.
pub fn probe(choice: &Choice) -> Option<String> {
    if !matches!(choice, Choice::Device) {
        return None;
    }
    let dev = cpal::default_host().default_output_device()?;
    dev.default_output_config().ok()?;
    Some(device_name(&dev))
}

fn device_name(dev: &cpal::Device) -> String {
    dev.description()
        .map(|d| d.name().trim().to_owned())
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Audio output".into())
}

/// Sample formats, the best first.
fn format_rank(f: SampleFormat) -> u8 {
    match f {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I24 => 2,
        SampleFormat::F64 => 3,
        SampleFormat::I16 => 4,
        SampleFormat::U16 => 5,
        SampleFormat::U32 => 6,
        SampleFormat::I8 => 7,
        SampleFormat::U8 => 8,
        _ => 9,
    }
}

/// The configuration for a track at `rate`: that rate when the device takes it (two channels, the best sample
/// format), else the device's own default.
fn choose(ranges: &[cpal::SupportedStreamConfigRange], rate: u32) -> Option<SupportedStreamConfig> {
    let ch_rank = |c: u16| match c {
        2 => 0,
        c if c > 2 => u32::from(c),
        _ => 100,
    };
    ranges
        .iter()
        .filter(|r| r.contains_rate(rate) && format_rank(r.sample_format()) < 9)
        .min_by_key(|r| (ch_rank(r.channels()), format_rank(r.sample_format())))
        .map(|r| r.with_sample_rate(rate))
}

fn open_device(rate: u32) -> Result<Output, String> {
    let dev = cpal::default_host().default_output_device().ok_or("no audio device")?;
    let ranges: Vec<_> = dev.supported_output_configs().map(|c| c.collect()).unwrap_or_default();
    let pick = match choose(&ranges, rate) {
        Some(p) => p,
        None => dev.default_output_config().map_err(|e| e.to_string())?,
    };
    let channels = usize::from(pick.channels().max(1));
    let sr = pick.sample_rate();
    // About 40 ms per callback where the device lets the app choose: pausing and seeking answer quickly.
    let fixed = match *pick.buffer_size() {
        SupportedBufferSize::Range { min, max } => Some((sr / 25).clamp(min, max)),
        SupportedBufferSize::Unknown => None,
    };
    let ring = Arc::new(Ring::new(sr, channels, RING_SECS));
    let failed = Arc::new(AtomicBool::new(false));
    let mut last = String::new();
    for buffer in [fixed.map(cpal::BufferSize::Fixed), Some(cpal::BufferSize::Default)].into_iter().flatten() {
        let cfg = StreamConfig { channels: pick.channels(), sample_rate: sr, buffer_size: buffer };
        match build(&dev, cfg, pick.sample_format(), ring.consumer(), failed.clone()) {
            Ok(stream) => {
                if let Err(e) = stream.play() {
                    last = e.to_string();
                    continue;
                }
                return Ok(Output { ring, name: device_name(&dev), kind: Kind::Device(Some(stream)), failed });
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn build(
    dev: &cpal::Device,
    cfg: StreamConfig,
    format: SampleFormat,
    consumer: Consumer,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    match format {
        SampleFormat::F32 => stream::<f32>(dev, cfg, consumer, failed),
        SampleFormat::F64 => stream::<f64>(dev, cfg, consumer, failed),
        SampleFormat::I32 => stream::<i32>(dev, cfg, consumer, failed),
        SampleFormat::I24 => stream::<cpal::I24>(dev, cfg, consumer, failed),
        SampleFormat::I16 => stream::<i16>(dev, cfg, consumer, failed),
        SampleFormat::U16 => stream::<u16>(dev, cfg, consumer, failed),
        SampleFormat::U32 => stream::<u32>(dev, cfg, consumer, failed),
        SampleFormat::I8 => stream::<i8>(dev, cfg, consumer, failed),
        SampleFormat::U8 => stream::<u8>(dev, cfg, consumer, failed),
        f => Err(format!("sample format {f} not handled")),
    }
}

fn stream<T>(
    dev: &cpal::Device,
    cfg: StreamConfig,
    mut consumer: Consumer,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let mut scratch: Vec<f32> = Vec::new();
    dev.build_output_stream::<T, _, _>(
        cfg,
        move |data: &mut [T], _| {
            if scratch.len() < data.len() {
                scratch.resize(data.len(), 0.0);
            }
            let s = &mut scratch[..data.len()];
            consumer.fill(s);
            for (d, x) in data.iter_mut().zip(s.iter()) {
                *d = T::from_sample(x.clamp(-1.0, 1.0));
            }
        },
        move |e| {
            // An underrun, no real-time priority, or the system moving the stream to another device: it plays on.
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            if !matches!(e.kind(), Xrun | RealtimeDenied | DeviceChanged) {
                failed.store(true, Ordering::Relaxed);
            }
        },
        None,
    )
    .map_err(|e| e.to_string())
}

/// Takes samples at real time (times `speed`) and throws them away.
struct NullSink {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NullSink {
    fn start(ring: Arc<Ring>, speed: f64, record: Option<Arc<Mutex<Vec<f32>>>>, gone: Option<Gone>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let mut c = ring.consumer();
        let stop2 = stop.clone();
        let thread = std::thread::Builder::new()
            .name("szn-audio-null".into())
            .spawn(move || {
                let (rate, ch) = (f64::from(ring.rate) * speed, ring.channels);
                let t0 = Instant::now();
                let mut done = 0u64;
                let mut buf: Vec<f32> = Vec::new();
                while !stop2.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                    if let Some((gone, failed)) = &gone {
                        match gone.load(Ordering::Relaxed) {
                            0 => {}
                            1 => {
                                failed.store(true, Ordering::Relaxed);
                                continue;
                            }
                            _ => continue,
                        }
                    }
                    let due = (t0.elapsed().as_secs_f64() * rate) as u64;
                    // After the machine slept, go on from now rather than taking it all at once.
                    let n = (due - done).min(ring.rate as u64 / 2) as usize;
                    done = due;
                    buf.resize(n * ch, 0.0);
                    // Kept locked while taking: whoever sees these frames counted as taken (a track's end) and then
                    // reads what was kept finds them there.
                    let mut kept = record.as_ref().map(|r| r.lock().unwrap_or_else(|e| e.into_inner()));
                    c.fill(&mut buf);
                    if let Some(k) = &mut kept {
                        k.extend_from_slice(&buf);
                    }
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for NullSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
