use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Canonical internal audio sample rate (16 kHz mono f32).
pub const SAMPLE_RATE_HZ: u32 = 16_000;

/// Absolute-clock PCM audio chunk (`u64` sample offset prevents 3h+ f32 drift).
#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub start_sample: u64,
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

impl AudioChunk {
    #[must_use]
    pub fn start_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        (self.start_sample as f64) / f64::from(self.sample_rate)
    }

    #[must_use]
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        (self.samples.len() as f64) / f64::from(self.sample_rate)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MediaProbe {
    pub file_name: String,
    pub duration_seconds: Option<f64>,
    pub sample_rate: u32,
    pub channels: u16,
    pub codec: String,
    pub container: String,
    pub has_center_channel: bool,
    pub decoder_backend: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeechSegment {
    pub start_sample: u64,
    pub end_sample: u64,
    pub avg_speech_prob: f32,
}

impl SpeechSegment {
    #[must_use]
    pub fn start_seconds(self) -> f64 {
        (self.start_sample as f64) / f64::from(SAMPLE_RATE_HZ)
    }

    #[must_use]
    pub fn end_seconds(self) -> f64 {
        (self.end_sample as f64) / f64::from(SAMPLE_RATE_HZ)
    }
}
