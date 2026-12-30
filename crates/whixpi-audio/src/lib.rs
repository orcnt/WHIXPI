//! WHIXPI audio probing, decoding, 5.1 smart downmixing, resampling, and safe FFmpeg fallback.
//!
//! Public entry points follow `docs/CRATE_API_CONTRACT.md` §5:
//! - [`probe_media`]
//! - [`decode_to_16k_mono`]
//! - [`detect_ffmpeg_source`]
//! - [`encode_mono_i16_wav`]
//! - [`extract_preview_wav`]

pub mod decode;
pub mod downmix;
pub mod ffmpeg;
pub mod preview;
pub mod resample;

pub use decode::{decode_to_16k_mono, probe_media};
pub use ffmpeg::detect_ffmpeg_source;
pub use preview::{PreviewWavOptions, PreviewWavOutput, encode_mono_i16_wav, extract_preview_wav};
