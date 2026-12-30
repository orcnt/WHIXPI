use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::audio::{AudioChunk, SpeechSegment};
use crate::config::{GlossaryEntry, OutputFormat};
use crate::error::Result;
use crate::language::LanguageCode;
use crate::mode::{ContentMode, ModePreset};
use crate::transcript::{DmmDocument, WordRecord};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AsrChunkOutput {
    pub text: String,
    pub words: Vec<WordRecord>,
    pub no_speech_prob: Option<f32>,
    pub avg_logprob: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerTurn {
    pub speaker_id: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

pub trait VadEngine: Send {
    fn name(&self) -> &'static str;
    fn detect_speech(
        &mut self,
        samples_16k: &[f32],
        preset: &ModePreset,
    ) -> Result<Vec<SpeechSegment>>;
}

pub trait VocalSeparator: Send {
    fn name(&self) -> &'static str;
    fn separate_vocals(&mut self, chunk: &AudioChunk) -> Result<AudioChunk>;
}

pub trait AsrEngine: Send {
    fn name(&self) -> &'static str;
    fn transcribe_chunk(
        &mut self,
        chunk: &AudioChunk,
        language: LanguageCode,
        mode: ContentMode,
    ) -> Result<AsrChunkOutput>;
}

pub trait AlignerEngine: Send {
    fn name(&self) -> &'static str;
    fn align(
        &mut self,
        chunk: &AudioChunk,
        raw_words: &[String],
        language: LanguageCode,
    ) -> Result<Vec<WordRecord>>;
}

pub trait PunctuationEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn process(&self, text: &str, mode: ContentMode, glossary: &[GlossaryEntry]) -> Result<String>;
}

pub trait DiarizerEngine: Send {
    fn name(&self) -> &'static str;
    fn diarize(&mut self, chunk: &AudioChunk) -> Result<Vec<SpeakerTurn>>;
}

pub trait Exporter: Send + Sync {
    fn format(&self) -> OutputFormat;
    fn extension(&self) -> &'static str;
    fn export(&self, doc: &DmmDocument, output_stem: &Path) -> Result<Vec<PathBuf>>;
}
