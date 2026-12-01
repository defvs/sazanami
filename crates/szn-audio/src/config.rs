//! Settings of the audio layer.

use std::path::PathBuf;

/// Where the external tools are and where temporary files go.
#[derive(Clone, Debug)]
pub struct AudioConfig {
    /// The `ffmpeg` binary, for TAK, APE, WavPack and TTA (local files only, SPEC §12).
    pub ffmpeg: PathBuf,
    /// The `ffprobe` binary, for the bit depth of ffmpeg sources (SPEC §2).
    pub ffprobe: PathBuf,
    /// Where ZIP members are unpacked for ffmpeg. Must be a local folder.
    pub temp_dir: PathBuf,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), temp_dir: std::env::temp_dir() }
    }
}
