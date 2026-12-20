//! TAK, APE, WavPack and TTA through ffmpeg, for the user's own local files only (SPEC §12).
//!
//! ffmpeg is asked for 32-bit output (`pcm_s32le`): its `s16` samples come out shifted left by 16, so shifting every
//! sample right by `32 − bits` gives the values of SPEC §2 for both `s16` and `s32` decoders.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use szn_model::{Error, PcmFormat, Result};

use super::Sink;
use crate::config::AudioConfig;
use crate::{enc, unsupported};

/// What ffprobe says of the first audio stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfProbe {
    /// Decoder name.
    pub codec: String,
    /// Sample format of the decoder output (`s16`, `s32p`, ...).
    pub sample_fmt: String,
    /// Sample rate.
    pub rate: u32,
    /// Channels.
    pub channels: u32,
    /// `bits_per_raw_sample`, when ffprobe gives one.
    pub bits_per_raw_sample: Option<u32>,
}

/// A tool that cannot be started (missing, not executable) gives an I/O error, not [`Error::Unsupported`]: the file is
/// not refused, and the library reads it again once the tool runs. The text stays "unsupported: cannot run ...".
fn cannot_run(tool: &str, e: &std::io::Error) -> Error {
    Error::Io(std::io::Error::other(unsupported(format!("cannot run {tool}: {e}"))))
}

fn file_arg(path: &Path) -> OsString {
    let mut s = OsString::from("file:");
    s.push(path.as_os_str());
    s
}

/// Runs ffprobe on a local file.
pub fn probe(cfg: &AudioConfig, path: &Path) -> Result<FfProbe> {
    let out = szn_sys::process::no_window(&mut Command::new(&cfg.ffprobe))
        .args(["-v", "error", "-protocol_whitelist", "file", "-select_streams", "a:0", "-show_entries"])
        .arg("stream=codec_name,sample_fmt,sample_rate,channels,bits_per_raw_sample")
        .args(["-of", "default=noprint_wrappers=1"])
        .arg(file_arg(path))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| cannot_run("ffprobe", &e))?;
    if !out.status.success() {
        return Err(enc(format!("ffprobe: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let mut p = FfProbe::default();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k {
            "codec_name" => p.codec = v.to_string(),
            "sample_fmt" => p.sample_fmt = v.to_string(),
            "sample_rate" => p.rate = v.parse().unwrap_or(0),
            "channels" => p.channels = v.parse().unwrap_or(0),
            "bits_per_raw_sample" => p.bits_per_raw_sample = v.parse().ok().filter(|&b| b > 0),
            _ => {}
        }
    }
    if p.codec.is_empty() {
        return Err(enc("ffprobe found no audio stream"));
    }
    Ok(p)
}

/// Decodes a local file with ffmpeg. `format` is the format of `S` already settled from ffprobe and the header.
/// Returns the frames given to `sink`.
pub fn decode(cfg: &AudioConfig, path: &Path, format: PcmFormat, sink: &mut dyn Sink) -> Result<u64> {
    let mut child = szn_sys::process::no_window(&mut Command::new(&cfg.ffmpeg))
        .args(["-nostdin", "-hide_banner", "-v", "error", "-protocol_whitelist", "file", "-i"])
        .arg(file_arg(path))
        .args(["-map", "0:a:0", "-c:a", "pcm_s32le", "-f", "s32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| cannot_run("ffmpeg", &e))?;
    let mut stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = (&mut stderr).take(64 * 1024).read_to_end(&mut s);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&s).into_owned()
    });
    let mut stdout = child.stdout.take().unwrap();
    let result = (|| -> Result<u64> {
        sink.format(format)?;
        let shift = 32 - u32::from(format.bits);
        let mask = (1i32 << shift) - 1;
        let frame = 4 * usize::from(format.channels);
        let mut buf = vec![0u8; 64 * 1024 * frame];
        let mut fill = 0usize;
        let mut samples = Vec::new();
        let mut frames = 0u64;
        loop {
            let n = stdout.read(&mut buf[fill..])?;
            fill += n;
            let whole = fill / frame * frame;
            if whole > 0 && (n == 0 || fill == buf.len()) {
                samples.clear();
                for b in buf[..whole].as_chunks::<4>().0 {
                    let v = i32::from_le_bytes(*b);
                    if v & mask != 0 {
                        return Err(enc("ffmpeg gave samples that are not left-aligned"));
                    }
                    samples.push(v >> shift);
                }
                sink.samples(&samples)?;
                frames += (whole / frame) as u64;
                buf.copy_within(whole..fill, 0);
                fill -= whole;
            }
            if n == 0 {
                if fill != 0 {
                    return Err(enc("ffmpeg output is not whole frames"));
                }
                return Ok(frames);
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    drop(stdout);
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    let frames = result?;
    if err.contains("Not yet implemented") {
        return Err(unsupported(format!("a feature ffmpeg cannot decode: {}", first_line(&err))));
    }
    if !status.success() {
        return Err(enc(format!("ffmpeg failed: {}", err.trim())));
    }
    if !err.trim().is_empty() {
        return Err(enc(format!("ffmpeg reported errors: {}", err.trim())));
    }
    Ok(frames)
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("").trim()
}

/// The bits of SPEC §2 for an ffmpeg source: `bits_per_raw_sample`, which must agree with the header's.
pub fn bits(p: &FfProbe, header_bits: u32) -> Result<u32> {
    if matches!(p.sample_fmt.as_str(), "flt" | "fltp" | "dbl" | "dblp") {
        return Err(unsupported("float PCM"));
    }
    if !matches!(p.sample_fmt.as_str(), "s16" | "s16p" | "s32" | "s32p") {
        return Err(unsupported(format!("ffmpeg sample format {}", p.sample_fmt)));
    }
    match p.bits_per_raw_sample {
        Some(b) if b != header_bits => Err(enc(format!("ffprobe says {b} bits, the header {header_bits}"))),
        Some(b) => Ok(b),
        None => Ok(header_bits),
    }
}
