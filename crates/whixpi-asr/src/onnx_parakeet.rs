//! ONNX Runtime dynamic-loaded Parakeet TDT ASR engine (`ort 2.0.0-rc.15`, `load-dynamic`).
//!
//! Runs the 3-session sherpa-onnx NeMo FastConformer TDT 0.6B layout
//! (`encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt`)
//! using the pure-Rust 128-bin NeMo Slaney log-mel extractor in [`crate::mel`].

use std::path::{Path, PathBuf};

use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::Tensor;
use whixpi_core::{
    AsrChunkOutput, AsrEngine, AudioChunk, ContentMode, LanguageCode, Result, SAMPLE_RATE_HZ,
    SpeechSegment, WhixpiError, WordRecord,
};

use crate::mel::{N_MELS, nemo_log_mel_128};
use crate::stitcher::stitch_pair_in_time_window;

pub const WINDOW_SAMPLES: usize = 30 * (SAMPLE_RATE_HZ as usize);
pub const OVERLAP_SAMPLES: usize = 2 * (SAMPLE_RATE_HZ as usize);
pub const STEP_SAMPLES: usize = WINDOW_SAMPLES - OVERLAP_SAMPLES;
pub const MAX_SEGMENT_SAMPLES: usize = STEP_SAMPLES;
pub const OVERLAP_MAX_WORDS: usize = 24;
const BOUNDARY_EDGE_GUARD_SEC: f64 = 0.15;
const ENC_DIM: usize = 1024;
const DEC_DIM: usize = 640;
const DEC_STATE_LAYERS: usize = 2;
const DEC_STATE_LEN: usize = DEC_STATE_LAYERS * DEC_DIM;
const FRAME_DURATION_SEC: f64 = 0.08;
const MAX_SYMBOLS_PER_STEP: usize = 8;
const TDT_DURATIONS: [usize; 5] = [0, 1, 2, 3, 4];
const SILENCE_RMS_THRESHOLD: f32 = 1e-4;

#[cfg(windows)]
const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(all(not(windows), not(target_os = "macos")))]
const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

#[derive(Debug, Clone)]
pub struct ParakeetOnnxConfig {
    pub model_dir: PathBuf,
    pub encoder_file: String,
    pub decoder_file: String,
    pub joiner_file: String,
    pub vocab_file: String,
    pub onnxruntime_dylib: Option<PathBuf>,
    pub allow_env_override: bool,
    pub intra_threads: usize,
}

impl ParakeetOnnxConfig {
    #[must_use]
    pub fn for_dir(model_dir: PathBuf) -> Self {
        Self {
            model_dir,
            encoder_file: "encoder.int8.onnx".to_string(),
            decoder_file: "decoder.int8.onnx".to_string(),
            joiner_file: "joiner.int8.onnx".to_string(),
            vocab_file: "tokens.txt".to_string(),
            onnxruntime_dylib: None,
            allow_env_override: false,
            intra_threads: 4,
        }
    }
}

/// ONNX Runtime dynamic-loaded Parakeet TDT ASR engine.
/// Designed to run inside short-lived per-stage subprocesses so OS reclaims 100% of RAM/VRAM
/// upon stage exit.
pub struct ParakeetOnnxEngine {
    config: ParakeetOnnxConfig,
    vocab: Vec<String>,
    blank_id: usize,
    encoder: Session,
    decoder: Session,
    joiner: Session,
    encoder_input_names: [String; 2],
    decoder_input_names: [String; 4],
    joiner_input_names: [String; 2],
}

impl ParakeetOnnxEngine {
    /// Loads `encoder`, `decoder`, `joiner` ONNX sessions and `tokens.txt` dynamically.
    ///
    /// Resolves the ONNX Runtime shared library in order:
    /// 1. `config.onnxruntime_dylib`
    /// 2. `<current_exe_dir>/<onnxruntime dylib>` (trusted app-adjacent runtime)
    /// 3. `ORT_DYLIB_PATH` environment variable (ONLY when `config.allow_env_override == true`)
    ///
    /// Never loads untrusted DLLs from `model_dir` or falls back to bare OS DLL search paths.
    /// Missing model files or runtime DLL return [`WhixpiError::ModelNotFound`] without panicking.
    pub fn load(config: ParakeetOnnxConfig) -> Result<Self> {
        validate_parakeet_files(&config)?;
        let init_path = resolve_ort_dylib(&config)?;
        let env_builder = ort::init_from(&init_path).map_err(|_| {
            WhixpiError::ModelNotFound(
                "failed to dynamically load ONNX Runtime library for Parakeet ASR".to_string(),
            )
        })?;

        let env = env_builder
            .with_name("whixpi-asr")
            .with_telemetry(false)
            .build()
            .map_err(|_| {
                WhixpiError::ModelNotFound(
                    "failed to initialize ONNX Runtime environment for Parakeet ASR".to_string(),
                )
            })?;

        Self::load_with_env(config, &env)
    }

    /// Loads `encoder`, `decoder`, `joiner` ONNX sessions and `tokens.txt` using a caller-supplied
    /// shared ONNX Runtime [`ort::environment::Environment`].
    ///
    /// Required when running Parakeet alongside other ONNX models in the same process because
    /// `ort 2.0.0-rc.15` permits only one `Environment` per process.
    pub fn load_with_env(
        config: ParakeetOnnxConfig,
        env: &ort::environment::Environment,
    ) -> Result<Self> {
        let (encoder_path, decoder_path, joiner_path, vocab_path) =
            validate_parakeet_files(&config)?;

        let vocab_text = std::fs::read_to_string(&vocab_path)?;
        let vocab = parse_sentencepiece_vocab(&vocab_text);
        if vocab.is_empty() {
            return Err(WhixpiError::Config(
                "Parakeet vocabulary file is empty".to_string(),
            ));
        }
        let blank_id = find_blank_id(&vocab);

        let threads = config.intra_threads.max(1);
        let encoder = build_session(env, &encoder_path, threads, "encoder")?;
        let decoder = build_session(env, &decoder_path, threads, "decoder")?;
        let joiner = build_session(env, &joiner_path, threads, "joiner")?;

        let encoder_input_names = extract_input_names::<2>(&encoder, "encoder")?;
        let decoder_input_names = extract_input_names::<4>(&decoder, "decoder")?;
        let joiner_input_names = extract_input_names::<2>(&joiner, "joiner")?;

        Ok(Self {
            config,
            vocab,
            blank_id,
            encoder,
            decoder,
            joiner,
            encoder_input_names,
            decoder_input_names,
            joiner_input_names,
        })
    }

    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    #[must_use]
    pub fn blank_id(&self) -> usize {
        self.blank_id
    }

    #[must_use]
    pub fn model_dir(&self) -> &Path {
        &self.config.model_dir
    }

    /// Reconstructs clean Turkish/English display words from SentencePiece tokens (`▁` boundary)
    /// paired with frame durations emitted by the TDT decoder.
    #[must_use]
    pub fn decode_tokens_to_words(
        &self,
        token_ids: &[(usize, f64, f64)],
        chunk_start_sec: f64,
    ) -> Vec<WordRecord> {
        decode_tokens_with_vocab(&self.vocab, token_ids, chunk_start_sec)
    }

    fn run_decoder_step(
        &mut self,
        token_id: usize,
        state_h: &[f32],
        state_c: &[f32],
    ) -> Result<(Vec<f32>, Vec<f32>, Vec<f32>)> {
        let tok_i32 = i32::try_from(token_id).map_err(|_| {
            WhixpiError::Platform("Parakeet token id exceeds i32 range".to_string())
        })?;
        let targets = Tensor::from_array(([1_usize, 1], vec![tok_i32])).map_err(|_| {
            WhixpiError::Platform("failed to build decoder targets tensor".to_string())
        })?;
        let target_len = Tensor::from_array(([1_usize], vec![1_i32])).map_err(|_| {
            WhixpiError::Platform("failed to build decoder target_length tensor".to_string())
        })?;
        let h_tensor = Tensor::from_array(([DEC_STATE_LAYERS, 1, DEC_DIM], state_h.to_vec()))
            .map_err(|_| {
                WhixpiError::Platform("failed to build decoder h-state tensor".to_string())
            })?;
        let c_tensor = Tensor::from_array(([DEC_STATE_LAYERS, 1, DEC_DIM], state_c.to_vec()))
            .map_err(|_| {
                WhixpiError::Platform("failed to build decoder c-state tensor".to_string())
            })?;

        let inputs: Vec<(&str, SessionInputValue<'_>)> = vec![
            (self.decoder_input_names[0].as_str(), targets.into()),
            (self.decoder_input_names[1].as_str(), target_len.into()),
            (self.decoder_input_names[2].as_str(), h_tensor.into()),
            (self.decoder_input_names[3].as_str(), c_tensor.into()),
        ];

        let outputs = self
            .decoder
            .run(SessionInputs::from(inputs))
            .map_err(|_| WhixpiError::Platform("Parakeet decoder inference failed".to_string()))?;

        let mut vals = outputs.values();
        let dec_out_val = vals.next().ok_or_else(|| {
            WhixpiError::Platform("Parakeet decoder missing output tensor at index 0".to_string())
        })?;
        let _prednet_len = vals.next();
        let next_h_val = vals.next().ok_or_else(|| {
            WhixpiError::Platform("Parakeet decoder missing state h tensor at index 2".to_string())
        })?;
        let next_c_val = vals.next().ok_or_else(|| {
            WhixpiError::Platform("Parakeet decoder missing state c tensor at index 3".to_string())
        })?;

        let (_dec_shape, dec_slice) = dec_out_val.try_extract_tensor::<f32>().map_err(|_| {
            WhixpiError::Platform("failed to extract Parakeet decoder output".to_string())
        })?;
        let (_h_shape, h_slice) = next_h_val.try_extract_tensor::<f32>().map_err(|_| {
            WhixpiError::Platform("failed to extract Parakeet decoder h state".to_string())
        })?;
        let (_c_shape, c_slice) = next_c_val.try_extract_tensor::<f32>().map_err(|_| {
            WhixpiError::Platform("failed to extract Parakeet decoder c state".to_string())
        })?;

        if dec_slice.len() != DEC_DIM {
            return Err(WhixpiError::Platform(format!(
                "Parakeet decoder output length mismatch: expected {DEC_DIM}, got {}",
                dec_slice.len()
            )));
        }
        if h_slice.len() != DEC_STATE_LEN || c_slice.len() != DEC_STATE_LEN {
            return Err(WhixpiError::Platform(format!(
                "Parakeet decoder state length mismatch: expected {DEC_STATE_LEN}, got h={} c={}",
                h_slice.len(),
                c_slice.len()
            )));
        }

        Ok((dec_slice.to_vec(), h_slice.to_vec(), c_slice.to_vec()))
    }

    fn transcribe_window(
        &mut self,
        window: &[f32],
        window_start_sec: f64,
    ) -> Result<(Vec<WordRecord>, Option<f64>)> {
        let rms = compute_rms(window);
        if rms < SILENCE_RMS_THRESHOLD {
            return Ok((Vec::new(), None));
        }

        let (mel, t_frames) = nemo_log_mel_128(window);
        if t_frames == 0 {
            return Ok((Vec::new(), None));
        }

        let t_frames_i64 = i64::try_from(t_frames)
            .map_err(|_| WhixpiError::Platform("mel frame count exceeds i64".to_string()))?;

        let audio_tensor =
            Tensor::from_array(([1_usize, N_MELS, t_frames], mel)).map_err(|_| {
                WhixpiError::Platform(
                    "failed to build Parakeet encoder audio_signal tensor".to_string(),
                )
            })?;
        let len_tensor = Tensor::from_array(([1_usize], vec![t_frames_i64])).map_err(|_| {
            WhixpiError::Platform("failed to build Parakeet encoder length tensor".to_string())
        })?;

        let enc_inputs: Vec<(&str, SessionInputValue<'_>)> = vec![
            (self.encoder_input_names[0].as_str(), audio_tensor.into()),
            (self.encoder_input_names[1].as_str(), len_tensor.into()),
        ];

        let enc_outputs = self
            .encoder
            .run(SessionInputs::from(enc_inputs))
            .map_err(|_| WhixpiError::Platform("Parakeet encoder inference failed".to_string()))?;

        let mut enc_vals = enc_outputs.values();
        let enc_out_val = enc_vals.next().ok_or_else(|| {
            WhixpiError::Platform("Parakeet encoder missing output tensor at index 0".to_string())
        })?;
        let enc_len_val = enc_vals.next().ok_or_else(|| {
            WhixpiError::Platform(
                "Parakeet encoder missing encoded_lengths tensor at index 1".to_string(),
            )
        })?;

        let (enc_shape, enc_data) = enc_out_val.try_extract_tensor::<f32>().map_err(|_| {
            WhixpiError::Platform("failed to extract Parakeet encoder output".to_string())
        })?;
        let (_len_shape, enc_len_data) = enc_len_val.try_extract_tensor::<i64>().map_err(|_| {
            WhixpiError::Platform("failed to extract Parakeet encoded_lengths".to_string())
        })?;

        if enc_shape.len() != 3 {
            return Err(WhixpiError::Platform(format!(
                "Parakeet encoder output rank mismatch: expected 3, got {}",
                enc_shape.len()
            )));
        }
        let enc_dim = usize::try_from(enc_shape[1]).map_err(|_| {
            WhixpiError::Platform("Parakeet encoder channel dimension is negative".to_string())
        })?;
        let t_shape = usize::try_from(enc_shape[2]).map_err(|_| {
            WhixpiError::Platform("Parakeet encoder time dimension is negative".to_string())
        })?;
        if enc_dim != ENC_DIM {
            return Err(WhixpiError::Platform(format!(
                "Parakeet encoder dim mismatch: expected {ENC_DIM}, got {enc_dim}"
            )));
        }
        if enc_data.len() < enc_dim.saturating_mul(t_shape) {
            return Err(WhixpiError::Platform(
                "Parakeet encoder output buffer shorter than declared shape".to_string(),
            ));
        }

        let raw_t_enc = enc_len_data.first().copied().unwrap_or(0);
        let t_enc = usize::try_from(raw_t_enc.max(0)).unwrap_or(0).min(t_shape);
        if t_enc == 0 {
            return Ok((Vec::new(), None));
        }

        // Copy encoder data out before running mutable decoder/joiner calls on `self`.
        let enc_buf = enc_data.to_vec();
        drop(enc_outputs);

        let vocab_len = self.vocab.len();
        let blank_id = self.blank_id;
        let mut state_h = vec![0.0_f32; DEC_STATE_LEN];
        let mut state_c = vec![0.0_f32; DEC_STATE_LEN];
        let (mut dec_out, next_h, next_c) = self.run_decoder_step(blank_id, &state_h, &state_c)?;
        state_h = next_h;
        state_c = next_c;

        let mut enc_frame = vec![0.0_f32; ENC_DIM];
        let mut tokens: Vec<(usize, f64, f64)> = Vec::new();
        let mut logprob_sum = 0.0_f64;
        let mut logprob_count = 0_usize;

        let mut t = 0_usize;
        let mut emitted_on_frame = 0_usize;
        while t < t_enc {
            for (c, slot) in enc_frame.iter_mut().enumerate() {
                *slot = enc_buf[c * t_shape + t];
            }

            let enc_t_tensor = Tensor::from_array(([1_usize, ENC_DIM, 1], enc_frame.clone()))
                .map_err(|_| {
                    WhixpiError::Platform(
                        "failed to build Parakeet joiner encoder tensor".to_string(),
                    )
                })?;
            let dec_t_tensor = Tensor::from_array(([1_usize, DEC_DIM, 1], dec_out.clone()))
                .map_err(|_| {
                    WhixpiError::Platform(
                        "failed to build Parakeet joiner decoder tensor".to_string(),
                    )
                })?;

            let join_inputs: Vec<(&str, SessionInputValue<'_>)> = vec![
                (self.joiner_input_names[0].as_str(), enc_t_tensor.into()),
                (self.joiner_input_names[1].as_str(), dec_t_tensor.into()),
            ];

            let join_outputs = self
                .joiner
                .run(SessionInputs::from(join_inputs))
                .map_err(|_| {
                    WhixpiError::Platform("Parakeet joiner inference failed".to_string())
                })?;

            let join_val = join_outputs.values().next().ok_or_else(|| {
                WhixpiError::Platform("Parakeet joiner missing output tensor".to_string())
            })?;
            let (_join_shape, logits) = join_val.try_extract_tensor::<f32>().map_err(|_| {
                WhixpiError::Platform("failed to extract Parakeet joiner logits".to_string())
            })?;

            if logits.len() < vocab_len {
                return Err(WhixpiError::Platform(format!(
                    "Parakeet joiner logits shorter than vocab: {} < {vocab_len}",
                    logits.len()
                )));
            }

            let token_logits = &logits[..vocab_len];
            let (token_id, token_logit) = argmax_slice(token_logits);
            let dur_end = logits.len().min(vocab_len + TDT_DURATIONS.len());
            let dur_idx = if dur_end > vocab_len {
                argmax_slice(&logits[vocab_len..dur_end]).0
            } else {
                0
            };
            let skip = TDT_DURATIONS.get(dur_idx).copied().unwrap_or(0);

            let token_logprob = if token_id != blank_id {
                Some(log_softmax_value(token_logits, token_logit))
            } else {
                None
            };
            drop(join_outputs);

            if token_id == blank_id {
                t = t.saturating_add(skip.max(1));
                emitted_on_frame = 0;
            } else {
                let dur_frames = skip.max(1);
                let rel_s = (t as f64) * FRAME_DURATION_SEC;
                let rel_e = (t.saturating_add(dur_frames).min(t_enc) as f64) * FRAME_DURATION_SEC;
                tokens.push((token_id, rel_s, rel_e));
                if let Some(lp) = token_logprob
                    && lp.is_finite()
                {
                    logprob_sum += lp;
                    logprob_count += 1;
                }

                let (new_dec, new_h, new_c) =
                    self.run_decoder_step(token_id, &state_h, &state_c)?;
                dec_out = new_dec;
                state_h = new_h;
                state_c = new_c;

                emitted_on_frame += 1;
                if skip > 0 {
                    t = t.saturating_add(skip);
                    emitted_on_frame = 0;
                } else if emitted_on_frame >= MAX_SYMBOLS_PER_STEP {
                    t = t.saturating_add(1);
                    emitted_on_frame = 0;
                }
            }
        }

        let words = decode_tokens_with_vocab(&self.vocab, &tokens, window_start_sec);
        let avg_lp = if logprob_count > 0 {
            Some(logprob_sum / (logprob_count as f64))
        } else {
            None
        };
        Ok((words, avg_lp))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioWindow {
    pub start_sample: usize,
    pub end_sample: usize,
}

impl AudioWindow {
    #[must_use]
    pub const fn len(&self) -> usize {
        self.end_sample.saturating_sub(self.start_sample)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.end_sample <= self.start_sample
    }
}

fn push_split_range(
    out: &mut Vec<AudioWindow>,
    start: usize,
    end: usize,
    window_len: usize,
    overlap_len: usize,
) {
    if end <= start {
        return;
    }
    if end - start <= window_len {
        out.push(AudioWindow {
            start_sample: start,
            end_sample: end,
        });
        return;
    }
    let step = window_len.saturating_sub(overlap_len).max(1);
    let mut pos = start;
    while pos < end {
        let win_end = pos.saturating_add(window_len).min(end);
        out.push(AudioWindow {
            start_sample: pos,
            end_sample: win_end,
        });
        if win_end == end {
            break;
        }
        pos = pos.saturating_add(step);
    }
}

/// Plans overlapping Parakeet inference windows for an audio chunk.
///
/// - When `speech_segments` is `Some(&[])` (VAD found zero speech), returns an empty vector so
///   background noise is never transcribed unnecessarily.
/// - When `speech_segments` is `Some(segments)` and non-empty, each segment overlapping the chunk
///   is clamped to chunk bounds and split into `<= 28s` windows with `2.0s` overlap.
/// - When `speech_segments` is `None` (no VAD provided), raw audio is split into `30s` windows
///   with `28s` stride (`2.0s` overlap), so words straddling `30s`/`60s`/`90s` boundaries are never
///   cut in half.
#[must_use]
pub fn plan_parakeet_windows(
    total_samples: usize,
    chunk_start_sample: u64,
    speech_segments: Option<&[SpeechSegment]>,
) -> Vec<AudioWindow> {
    if total_samples == 0 {
        return Vec::new();
    }

    if let Some(segments) = speech_segments {
        if segments.is_empty() {
            return Vec::new();
        }
        let chunk_end_sample = chunk_start_sample.saturating_add(total_samples as u64);
        let mut clamped: Vec<(usize, usize)> = segments
            .iter()
            .filter_map(|seg| {
                let s = seg.start_sample.max(chunk_start_sample);
                let e = seg.end_sample.min(chunk_end_sample);
                if e <= s {
                    return None;
                }
                let rel_s = usize::try_from(s - chunk_start_sample).ok()?;
                let rel_e = usize::try_from(e - chunk_start_sample).ok()?;
                (rel_e > rel_s).then_some((rel_s, rel_e.min(total_samples)))
            })
            .collect();

        if clamped.is_empty() {
            return Vec::new();
        }

        clamped.sort_unstable_by_key(|&(s, e)| (s, e));
        let mut windows = Vec::new();
        for (s, e) in clamped {
            push_split_range(&mut windows, s, e, MAX_SEGMENT_SAMPLES, OVERLAP_SAMPLES);
        }
        return windows;
    }

    let mut windows = Vec::new();
    push_split_range(
        &mut windows,
        0,
        total_samples,
        WINDOW_SAMPLES,
        OVERLAP_SAMPLES,
    );
    windows
}

fn has_covering_word(words: &[WordRecord], start: f64, end: f64) -> bool {
    words.iter().any(|w| {
        if let (Some(ws), Some(we)) = (w.start, w.end) {
            ws <= end + BOUNDARY_EDGE_GUARD_SEC && we >= start - BOUNDARY_EDGE_GUARD_SEC
        } else {
            false
        }
    })
}

/// Stitches decoded Parakeet windows across overlapping boundaries while keeping disjoint VAD
/// segments isolated so repeated words separated by silence are never deduplicated.
///
/// Within an overlapping pair `[ov_start, ov_end]`, edge-truncated boundary words are trimmed
/// when the neighboring window provides full audio coverage before running
/// [`stitch_overlapping_chunks`].
#[must_use]
pub fn stitch_parakeet_windows(
    window_results: &[(AudioWindow, Vec<WordRecord>)],
    base_start_sec: f64,
    max_overlap_words: usize,
) -> Vec<WordRecord> {
    stitch_parakeet_windows_for_language(
        window_results,
        base_start_sec,
        max_overlap_words,
        LanguageCode::Tr,
    )
}

/// Language-aware variant of [`stitch_parakeet_windows`].
#[must_use]
pub fn stitch_parakeet_windows_for_language(
    window_results: &[(AudioWindow, Vec<WordRecord>)],
    base_start_sec: f64,
    max_overlap_words: usize,
    language: LanguageCode,
) -> Vec<WordRecord> {
    let mut output: Vec<WordRecord> = Vec::new();
    let mut active_words: Vec<WordRecord> = Vec::new();
    let mut active_end_sample: Option<usize> = None;

    for (win, words) in window_results {
        if words.is_empty() {
            continue;
        }
        let Some(prev_end_sample) = active_end_sample else {
            active_words = words.clone();
            active_end_sample = Some(win.end_sample);
            continue;
        };

        if win.start_sample < prev_end_sample {
            let ov_start_sec =
                base_start_sec + (win.start_sample as f64) / f64::from(SAMPLE_RATE_HZ);
            let ov_end_sec = base_start_sec + (prev_end_sample as f64) / f64::from(SAMPLE_RATE_HZ);

            let mut left = active_words;
            while let Some(tail) = left.last() {
                if let (Some(ws), Some(we)) = (tail.start, tail.end)
                    && we >= ov_end_sec - BOUNDARY_EDGE_GUARD_SEC
                    && has_covering_word(words, ws, we)
                {
                    left.pop();
                } else {
                    break;
                }
            }

            let mut right_start = 0_usize;
            while let Some(head) = words.get(right_start) {
                if let (Some(ws), Some(we)) = (head.start, head.end)
                    && ws <= ov_start_sec + BOUNDARY_EDGE_GUARD_SEC
                    && has_covering_word(&left, ws, we)
                {
                    right_start += 1;
                } else {
                    break;
                }
            }
            let right = &words[right_start..];
            active_words = stitch_pair_in_time_window(
                &left,
                right,
                ov_start_sec,
                ov_end_sec,
                max_overlap_words,
                language,
            );
            active_end_sample = Some(prev_end_sample.max(win.end_sample));
        } else {
            output.append(&mut active_words);
            active_words = words.clone();
            active_end_sample = Some(win.end_sample);
        }
    }

    output.append(&mut active_words);
    for (idx, word) in output.iter_mut().enumerate() {
        word.id = u32::try_from(idx + 1).unwrap_or(u32::MAX);
    }
    output
}

impl ParakeetOnnxEngine {
    /// Transcribes an audio chunk using optional VAD speech segments.
    ///
    /// When `speech_segments` is provided, segments longer than `28s` are split into `<= 28s`
    /// windows with `2.0s` overlap. Otherwise raw audio is chunked with `30s` windows and `28s`
    /// stride (`2.0s` overlap) and stitched via [`stitch_parakeet_windows`].
    pub fn transcribe_chunk_with_segments(
        &mut self,
        chunk: &AudioChunk,
        language: LanguageCode,
        _mode: ContentMode,
        speech_segments: Option<&[SpeechSegment]>,
    ) -> Result<AsrChunkOutput> {
        if chunk.samples.is_empty() {
            return Ok(AsrChunkOutput {
                text: String::new(),
                words: Vec::new(),
                no_speech_prob: Some(1.0),
                avg_logprob: None,
            });
        }

        if chunk.sample_rate != SAMPLE_RATE_HZ {
            return Err(WhixpiError::Config(format!(
                "Parakeet TDT ONNX expects {SAMPLE_RATE_HZ} Hz mono audio, got {} Hz",
                chunk.sample_rate
            )));
        }

        let base_start_sec = chunk.start_seconds();
        let windows =
            plan_parakeet_windows(chunk.samples.len(), chunk.start_sample, speech_segments);
        let mut window_results: Vec<(AudioWindow, Vec<WordRecord>)> =
            Vec::with_capacity(windows.len());
        let mut lp_weighted_sum = 0.0_f64;
        let mut lp_weight_total = 0_usize;

        for win in windows {
            let slice = &chunk.samples[win.start_sample..win.end_sample];
            let window_start_sec =
                base_start_sec + (win.start_sample as f64) / f64::from(SAMPLE_RATE_HZ);
            let (win_words, win_lp) = self.transcribe_window(slice, window_start_sec)?;
            if !win_words.is_empty() {
                if let Some(lp) = win_lp {
                    lp_weighted_sum += lp * (win_words.len() as f64);
                    lp_weight_total += win_words.len();
                }
                window_results.push((win, win_words));
            }
        }

        let all_words = stitch_parakeet_windows_for_language(
            &window_results,
            base_start_sec,
            OVERLAP_MAX_WORDS,
            language,
        );
        if all_words.is_empty() {
            return Ok(AsrChunkOutput {
                text: String::new(),
                words: Vec::new(),
                no_speech_prob: Some(1.0),
                avg_logprob: None,
            });
        }

        let text = all_words
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let avg_logprob = if lp_weight_total > 0 {
            Some((lp_weighted_sum / (lp_weight_total as f64)) as f32)
        } else {
            None
        };

        Ok(AsrChunkOutput {
            text,
            words: all_words,
            no_speech_prob: Some(0.0),
            avg_logprob,
        })
    }
}

impl AsrEngine for ParakeetOnnxEngine {
    fn name(&self) -> &'static str {
        "parakeet-tdt-onnx"
    }

    fn transcribe_chunk(
        &mut self,
        chunk: &AudioChunk,
        language: LanguageCode,
        mode: ContentMode,
    ) -> Result<AsrChunkOutput> {
        self.transcribe_chunk_with_segments(chunk, language, mode, None)
    }
}

/// Reconstructs clean Turkish/English display words from SentencePiece tokens (`▁` boundary)
/// paired with frame durations emitted by the TDT decoder.
#[must_use]
pub fn decode_tokens_with_vocab(
    vocab: &[String],
    token_ids: &[(usize, f64, f64)],
    chunk_start_sec: f64,
) -> Vec<WordRecord> {
    let mut words: Vec<WordRecord> = Vec::new();
    let mut current = String::new();
    let mut cur_start: Option<f64> = None;
    let mut cur_end: Option<f64> = None;

    for &(tid, rel_s, rel_e) in token_ids {
        let Some(piece) = vocab.get(tid) else {
            continue;
        };
        if piece.is_empty() || piece == "<blk>" || piece == "<blank>" || piece == "<pad>" {
            continue;
        }

        let starts_new_word = piece.starts_with('\u{2581}') || piece.starts_with(' ');
        let clean = piece.trim_start_matches(['\u{2581}', ' ']);
        if starts_new_word && !current.is_empty() {
            let id = u32::try_from(words.len() + 1).unwrap_or(u32::MAX);
            words.push(WordRecord::from_raw(
                id,
                std::mem::take(&mut current),
                cur_start.map(|v| chunk_start_sec + v),
                cur_end.map(|v| chunk_start_sec + v),
                None,
            ));
            cur_start = None;
            cur_end = None;
        }

        if !clean.is_empty() {
            if cur_start.is_none() {
                cur_start = Some(rel_s);
            }
            cur_end = Some(rel_e);
            current.push_str(clean);
        }
    }

    if !current.is_empty() {
        let id = u32::try_from(words.len() + 1).unwrap_or(u32::MAX);
        words.push(WordRecord::from_raw(
            id,
            current,
            cur_start.map(|v| chunk_start_sec + v),
            cur_end.map(|v| chunk_start_sec + v),
            None,
        ));
    }

    words
}

#[must_use]
pub fn parse_sentencepiece_vocab(content: &str) -> Vec<String> {
    const MAX_VOCAB_ID: usize = 512_000;
    let mut entries: Vec<(usize, String)> = Vec::new();
    for (line_idx, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        if let Some((tok, id_str)) = trimmed.rsplit_once(' ')
            && let Ok(parsed_id) = id_str.trim().parse::<usize>()
        {
            if parsed_id <= MAX_VOCAB_ID {
                entries.push((parsed_id, tok.to_string()));
            }
            continue;
        }
        if line_idx > MAX_VOCAB_ID {
            continue;
        }
        entries.push((line_idx, trimmed.to_string()));
    }
    if entries.is_empty() {
        return Vec::new();
    }
    let max_id = entries.iter().map(|(id, _)| *id).max().unwrap_or(0);
    let mut table = vec![String::new(); max_id.saturating_add(1)];
    for (id, tok) in entries {
        if let Some(slot) = table.get_mut(id) {
            *slot = tok;
        }
    }
    table
}

fn validate_parakeet_files(
    config: &ParakeetOnnxConfig,
) -> Result<(PathBuf, PathBuf, PathBuf, PathBuf)> {
    let encoder_path = config.model_dir.join(&config.encoder_file);
    if !encoder_path.is_file() {
        return Err(WhixpiError::ModelNotFound(format!(
            "missing Parakeet encoder ONNX file ({})",
            config.encoder_file
        )));
    }

    let decoder_path = config.model_dir.join(&config.decoder_file);
    if !decoder_path.is_file() {
        return Err(WhixpiError::ModelNotFound(format!(
            "missing Parakeet decoder ONNX file ({})",
            config.decoder_file
        )));
    }

    let joiner_path = config.model_dir.join(&config.joiner_file);
    if !joiner_path.is_file() {
        return Err(WhixpiError::ModelNotFound(format!(
            "missing Parakeet joiner ONNX file ({})",
            config.joiner_file
        )));
    }

    let vocab_path = config.model_dir.join(&config.vocab_file);
    if !vocab_path.is_file() {
        return Err(WhixpiError::ModelNotFound(format!(
            "missing Parakeet vocabulary file ({})",
            config.vocab_file
        )));
    }

    Ok((encoder_path, decoder_path, joiner_path, vocab_path))
}

fn find_blank_id(vocab: &[String]) -> usize {
    vocab
        .iter()
        .position(|tok| tok == "<blk>" || tok == "<blank>")
        .unwrap_or_else(|| vocab.len().saturating_sub(1))
}

fn resolve_ort_dylib_with_env(
    config: &ParakeetOnnxConfig,
    exe_dir: Option<&Path>,
    env_ort_dylib: Option<&std::ffi::OsStr>,
) -> Result<PathBuf> {
    if let Some(dylib) = &config.onnxruntime_dylib {
        if !dylib.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "configured onnxruntime shared library was not found".to_string(),
            ));
        }
        return Ok(dylib.clone());
    }
    if let Some(dir) = exe_dir {
        let exe_sibling = dir.join(ORT_DYLIB_NAME);
        if exe_sibling.is_file() {
            return Ok(exe_sibling);
        }
    }
    if config.allow_env_override
        && let Some(env_val) = env_ort_dylib
        && !env_val.is_empty()
    {
        let env_path = PathBuf::from(env_val);
        if !env_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "ORT_DYLIB_PATH shared library was not found".to_string(),
            ));
        }
        return Ok(env_path);
    }
    Err(WhixpiError::ModelNotFound(
        "ONNX Runtime shared library was not found beside executable".to_string(),
    ))
}

fn resolve_ort_dylib(config: &ParakeetOnnxConfig) -> Result<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let env_val = if config.allow_env_override {
        std::env::var_os("ORT_DYLIB_PATH")
    } else {
        None
    };
    resolve_ort_dylib_with_env(config, exe_dir.as_deref(), env_val.as_deref())
}

fn build_session(
    env: &ort::environment::Environment,
    model_path: &Path,
    threads: usize,
    role: &str,
) -> Result<Session> {
    Session::builder(env)
        .map_err(|_| {
            WhixpiError::Platform(format!("failed to create Parakeet {role} session builder"))
        })?
        .with_intra_threads(threads)
        .map_err(|_| WhixpiError::Platform(format!("failed to set Parakeet {role} thread count")))?
        .commit_from_file(model_path)
        .map_err(|_| {
            WhixpiError::ModelNotFound(format!(
                "failed to load Parakeet {role} ONNX graph into ONNX Runtime"
            ))
        })
}

fn extract_input_names<const N: usize>(session: &Session, role: &str) -> Result<[String; N]> {
    let inputs = session.inputs();
    if inputs.len() < N {
        return Err(WhixpiError::ModelNotFound(format!(
            "Parakeet {role} ONNX graph expected at least {N} inputs, found {}",
            inputs.len()
        )));
    }
    let names: Vec<String> = inputs
        .iter()
        .take(N)
        .map(|outlet| outlet.name().to_string())
        .collect();
    names.try_into().map_err(|_| {
        WhixpiError::Platform(format!("failed to collect Parakeet {role} input names"))
    })
}

fn compute_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0_f64;
    for &s in samples {
        if s.is_finite() {
            let v = f64::from(s);
            sum_sq += v * v;
        }
    }
    (sum_sq / (samples.len() as f64)).sqrt() as f32
}

fn argmax_slice(values: &[f32]) -> (usize, f32) {
    let mut best_idx = 0_usize;
    let mut best_val = f32::NEG_INFINITY;
    for (idx, &v) in values.iter().enumerate() {
        let candidate = if v.is_finite() { v } else { f32::NEG_INFINITY };
        if candidate > best_val {
            best_val = candidate;
            best_idx = idx;
        }
    }
    (best_idx, best_val)
}

fn log_softmax_value(logits: &[f32], target_logit: f32) -> f64 {
    if !target_logit.is_finite() {
        return f64::NEG_INFINITY;
    }
    let max_val = logits
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(f32::NEG_INFINITY, f32::max);
    if !max_val.is_finite() {
        return f64::NEG_INFINITY;
    }
    let max_f64 = f64::from(max_val);
    let sum_exp: f64 = logits
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .map(|v| (f64::from(v) - max_f64).exp())
        .sum();
    f64::from(target_logit) - (max_f64 + sum_exp.ln())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn read_wav_pcm16_mono_f32(path: &Path, max_samples: Option<usize>) -> Result<(u32, Vec<f32>)> {
        let data = std::fs::read(path)?;
        if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
            return Err(WhixpiError::Config("invalid WAV header".to_string()));
        }

        let mut pos = 12_usize;
        let mut sample_rate = 0_u32;
        let mut channels = 0_u16;
        let mut bits_per_sample = 0_u16;
        let mut audio_format = 0_u16;
        let mut pcm_bytes: &[u8] = &[];

        while pos + 8 <= data.len() {
            let chunk_id = &data[pos..pos + 4];
            let chunk_size =
                u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                    as usize;
            let body_start = pos + 8;
            let body_end = body_start.saturating_add(chunk_size).min(data.len());
            if chunk_id == b"fmt " && body_end - body_start >= 16 {
                audio_format = u16::from_le_bytes([data[body_start], data[body_start + 1]]);
                channels = u16::from_le_bytes([data[body_start + 2], data[body_start + 3]]);
                sample_rate = u32::from_le_bytes([
                    data[body_start + 4],
                    data[body_start + 5],
                    data[body_start + 6],
                    data[body_start + 7],
                ]);
                bits_per_sample =
                    u16::from_le_bytes([data[body_start + 14], data[body_start + 15]]);
            } else if chunk_id == b"data" {
                pcm_bytes = &data[body_start..body_end];
                break;
            }
            pos = body_end + (chunk_size & 1);
        }

        if audio_format != 1 || channels != 1 || bits_per_sample != 16 || sample_rate == 0 {
            return Err(WhixpiError::Config(format!(
                "unsupported WAV fmt: format={audio_format} ch={channels} bits={bits_per_sample} sr={sample_rate}"
            )));
        }

        let total_samples = pcm_bytes.len() / 2;
        let take = max_samples.map_or(total_samples, |m| total_samples.min(m));
        let mut samples = Vec::with_capacity(take);
        for &pair in pcm_bytes.as_chunks::<2>().0.iter().take(take) {
            let v = i16::from_le_bytes(pair);
            samples.push(f32::from(v) / 32768.0);
        }
        Ok((sample_rate, samples))
    }

    #[test]
    fn parses_vocab_and_reconstructs_turkish_words() {
        let vocab_txt = "<blk> 0\n\u{2581}Mer 1\nhaba 2\n\u{2581}dünya 3\n";
        let vocab = parse_sentencepiece_vocab(vocab_txt);
        assert_eq!(vocab.get(1).map(String::as_str), Some("\u{2581}Mer"));
        assert_eq!(find_blank_id(&vocab), 0);

        let words = decode_tokens_with_vocab(
            &vocab,
            &[(1, 0.1, 0.25), (2, 0.25, 0.5), (0, 0.5, 0.6), (3, 0.6, 1.1)],
            10.0,
        );
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].word, "Merhaba");
        assert_eq!(words[0].start, Some(10.1));
        assert_eq!(words[0].end, Some(10.5));
        assert_eq!(words[1].word, "dünya");
        assert_eq!(words[1].start, Some(10.6));
    }

    #[test]
    fn parse_vocab_rejects_huge_ids_and_empty_input() {
        assert!(parse_sentencepiece_vocab("").is_empty());
        assert!(parse_sentencepiece_vocab("\n\r\n\n").is_empty());
        assert!(parse_sentencepiece_vocab("only_huge 512001\n").is_empty());

        let vocab = parse_sentencepiece_vocab("<blk> 0\nhuge 999999999999\n\u{2581}ok 2\n");
        assert_eq!(vocab.len(), 3);
        assert_eq!(vocab[0], "<blk>");
        assert_eq!(vocab[1], "");
        assert_eq!(vocab[2], "\u{2581}ok");
    }

    #[test]
    fn missing_model_returns_model_not_found_without_panic() {
        let cfg = ParakeetOnnxConfig::for_dir(PathBuf::from("definitely_missing_parakeet_dir"));
        let err = ParakeetOnnxEngine::load(cfg);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
    }

    #[test]
    fn plan_parakeet_windows_uses_overlap_for_40s_raw_audio() {
        let sr = SAMPLE_RATE_HZ as usize;
        let total = 40 * sr;
        let windows = plan_parakeet_windows(total, 0, None);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].start_sample, 0);
        assert_eq!(windows[0].end_sample, 30 * sr);
        assert_eq!(windows[1].start_sample, 28 * sr);
        assert_eq!(windows[1].end_sample, 40 * sr);
        assert_eq!(windows[0].end_sample - windows[1].start_sample, 2 * sr);

        let exact_30s = plan_parakeet_windows(30 * sr, 0, None);
        assert_eq!(exact_30s.len(), 1);
        assert!(plan_parakeet_windows(0, 0, None).is_empty());
    }

    #[test]
    fn plan_parakeet_windows_distinguishes_empty_vad_from_none() {
        let sr = SAMPLE_RATE_HZ as usize;
        let total = 40 * sr;
        assert!(plan_parakeet_windows(total, 0, Some(&[])).is_empty());
        assert_eq!(plan_parakeet_windows(total, 0, None).len(), 2);
    }

    #[test]
    fn plan_parakeet_windows_splits_long_vad_segments_to_28s_with_2s_overlap() {
        let sr = SAMPLE_RATE_HZ as u64;
        let segs = [
            SpeechSegment {
                start_sample: 2 * sr,
                end_sample: 12 * sr,
                avg_speech_prob: 0.9,
            },
            SpeechSegment {
                start_sample: 15 * sr,
                end_sample: 60 * sr, // 45s long segment -> split <= 28s with 2s overlap
                avg_speech_prob: 0.95,
            },
        ];
        let windows = plan_parakeet_windows((65 * sr) as usize, 0, Some(&segs));
        assert_eq!(windows.len(), 3);
        assert_eq!(
            windows[0],
            AudioWindow {
                start_sample: 2 * sr as usize,
                end_sample: 12 * sr as usize
            }
        );
        assert_eq!(
            windows[1],
            AudioWindow {
                start_sample: 15 * sr as usize,
                end_sample: 43 * sr as usize
            }
        );
        assert_eq!(
            windows[2],
            AudioWindow {
                start_sample: 41 * sr as usize,
                end_sample: 60 * sr as usize
            }
        );
        for w in &windows {
            assert!(w.len() <= MAX_SEGMENT_SAMPLES);
        }
        assert_eq!(
            windows[1].end_sample - windows[2].start_sample,
            2 * sr as usize
        );

        // Non-overlapping chunk returns empty.
        let outside = plan_parakeet_windows((10 * sr) as usize, 100 * sr, Some(&segs));
        assert!(outside.is_empty());
    }

    #[test]
    fn stitch_parakeet_windows_recovers_word_split_at_30s_boundary_without_duplication() {
        let sr = SAMPLE_RATE_HZ as usize;
        let w0 = AudioWindow {
            start_sample: 0,
            end_sample: 30 * sr,
        };
        let w1 = AudioWindow {
            start_sample: 28 * sr,
            end_sample: 42 * sr,
        };

        // Word "kelime" spans 29.7..30.2s: window 0 cuts it off as "kel", window 1 captures full word.
        let words0 = vec![
            WordRecord::from_raw(1, "otuzuncu".to_string(), Some(27.5), Some(28.0), None),
            WordRecord::from_raw(2, "saniye".to_string(), Some(28.2), Some(28.8), None),
            WordRecord::from_raw(3, "sınırında".to_string(), Some(28.9), Some(29.5), None),
            WordRecord::from_raw(4, "kel".to_string(), Some(29.7), Some(30.0), None),
        ];
        let words1 = vec![
            WordRecord::from_raw(1, "saniye".to_string(), Some(28.2), Some(28.8), None),
            WordRecord::from_raw(2, "sınırında".to_string(), Some(28.9), Some(29.5), None),
            WordRecord::from_raw(3, "kelime".to_string(), Some(29.7), Some(30.2), None),
            WordRecord::from_raw(4, "bölünmez".to_string(), Some(30.4), Some(31.0), None),
        ];

        let merged = stitch_parakeet_windows(&[(w0, words0), (w1, words1)], 0.0, OVERLAP_MAX_WORDS);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            texts,
            vec!["otuzuncu", "saniye", "sınırında", "kelime", "bölünmez"]
        );
        assert_eq!(merged[3].start, Some(29.7));
        assert_eq!(merged[3].end, Some(30.2));
        for (idx, w) in merged.iter().enumerate() {
            assert_eq!(w.id, (idx + 1) as u32);
        }
    }

    #[test]
    fn stitch_parakeet_windows_keeps_repeated_word_across_disjoint_vad_segments() {
        let sr = SAMPLE_RATE_HZ as usize;
        let seg1 = AudioWindow {
            start_sample: 0,
            end_sample: 5 * sr,
        };
        let seg2 = AudioWindow {
            start_sample: 10 * sr,
            end_sample: 15 * sr,
        };

        let words1 = vec![WordRecord::from_raw(
            1,
            "evet".to_string(),
            Some(4.1),
            Some(4.5),
            None,
        )];
        let words2 = vec![WordRecord::from_raw(
            1,
            "evet".to_string(),
            Some(10.2),
            Some(10.6),
            None,
        )];

        let merged =
            stitch_parakeet_windows(&[(seg1, words1), (seg2, words2)], 0.0, OVERLAP_MAX_WORDS);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["evet", "evet"]);
        assert_eq!(merged[0].id, 1);
        assert_eq!(merged[1].id, 2);
    }

    #[test]
    fn stitch_parakeet_windows_never_deletes_speech_when_two_words_repeat_later() {
        let sr = SAMPLE_RATE_HZ as usize;
        let w0 = AudioWindow {
            start_sample: 0,
            end_sample: 30 * sr,
        };
        let w1 = AudioWindow {
            start_sample: 28 * sr,
            end_sample: 42 * sr,
        };

        // Overlap is [28s, 30s]. `w0` ends with "ve bu" at 28.5..29.2s, while `w1` misses those
        // tokens at the boundary and legitimately repeats "ve bu" ~7s later at 35.8..36.4s.
        let words0 = vec![
            WordRecord::from_raw(1, "başta".to_string(), Some(27.0), Some(27.4), None),
            WordRecord::from_raw(2, "ve".to_string(), Some(28.5), Some(28.8), None),
            WordRecord::from_raw(3, "bu".to_string(), Some(28.9), Some(29.2), None),
        ];
        let mut words1 = vec![
            WordRecord::from_raw(1, "arada".to_string(), Some(28.3), Some(28.7), None),
            WordRecord::from_raw(2, "bir".to_string(), Some(28.8), Some(29.1), None),
            WordRecord::from_raw(3, "çok".to_string(), Some(29.2), Some(29.6), None),
            WordRecord::from_raw(4, "farklı".to_string(), Some(29.7), Some(30.2), None),
            WordRecord::from_raw(5, "önemli".to_string(), Some(31.0), Some(31.6), None),
            WordRecord::from_raw(6, "cümleler".to_string(), Some(32.0), Some(32.8), None),
            WordRecord::from_raw(7, "konuşuluyor".to_string(), Some(33.0), Some(34.0), None),
            WordRecord::from_raw(8, "ve".to_string(), Some(35.8), Some(36.0), None),
            WordRecord::from_raw(9, "bu".to_string(), Some(36.1), Some(36.4), None),
            WordRecord::from_raw(10, "sürer".to_string(), Some(36.6), Some(37.1), None),
        ];
        for (i, w) in words1.iter_mut().enumerate() {
            w.id = (i + 1) as u32;
        }

        let merged = stitch_parakeet_windows(&[(w0, words0), (w1, words1)], 0.0, OVERLAP_MAX_WORDS);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "başta",
                "ve",
                "bu",
                "arada",
                "bir",
                "çok",
                "farklı",
                "önemli",
                "cümleler",
                "konuşuluyor",
                "ve",
                "bu",
                "sürer",
            ]
        );
    }

    #[test]
    fn stitch_parakeet_windows_keeps_same_word_across_silent_overlap() {
        let sr = SAMPLE_RATE_HZ as usize;
        let w0 = AudioWindow {
            start_sample: 0,
            end_sample: 30 * sr,
        };
        let w1 = AudioWindow {
            start_sample: 28 * sr,
            end_sample: 40 * sr,
        };

        // Overlap [28s, 30s] is silent; 26s last word and 31s first word happen to be identical.
        let words0 = vec![WordRecord::from_raw(
            1,
            "tamam".to_string(),
            Some(26.0),
            Some(26.5),
            None,
        )];
        let words1 = vec![
            WordRecord::from_raw(1, "tamam".to_string(), Some(31.0), Some(31.5), None),
            WordRecord::from_raw(2, "devam".to_string(), Some(31.7), Some(32.2), None),
        ];

        let merged = stitch_parakeet_windows(&[(w0, words0), (w1, words1)], 0.0, OVERLAP_MAX_WORDS);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["tamam", "tamam", "devam"]);
    }

    #[test]
    fn missing_configured_ort_dylib_returns_model_not_found_without_panic() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "whixpi_parakeet_missing_ort_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        for name in [
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ] {
            std::fs::write(dir.join(name), b"stub")?;
        }
        let mut cfg = ParakeetOnnxConfig::for_dir(dir.clone());
        cfg.onnxruntime_dylib = Some(dir.join("nonexistent_onnxruntime.dll"));
        let err = ParakeetOnnxEngine::load(cfg);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
        Ok(())
    }

    #[test]
    fn strict_ort_policy_ignores_env_override_and_model_dir_dll() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("whixpi_parakeet_strict_ort_{}", std::process::id()));
        let exe_dir = dir.join("exe");
        let model_dir = dir.join("model");
        std::fs::create_dir_all(&exe_dir)?;
        std::fs::create_dir_all(&model_dir)?;
        let model_dll = model_dir.join(ORT_DYLIB_NAME);
        let env_dll = dir.join("env_ort.dll");
        std::fs::write(&model_dll, b"untrusted-model-dll")?;
        std::fs::write(&env_dll, b"env-override-dll")?;

        let mut cfg = ParakeetOnnxConfig::for_dir(model_dir);
        assert!(!cfg.allow_env_override);
        let res_strict =
            resolve_ort_dylib_with_env(&cfg, Some(&exe_dir), Some(env_dll.as_os_str()));
        assert!(matches!(res_strict, Err(WhixpiError::ModelNotFound(_))));

        cfg.allow_env_override = true;
        let res_allowed =
            resolve_ort_dylib_with_env(&cfg, Some(&exe_dir), Some(env_dll.as_os_str()))?;
        assert_eq!(res_allowed, env_dll);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn live_parakeet_transcribes_turkish_and_rejects_silence() -> Result<()> {
        let (Some(model_dir), Some(ort_dll), Some(speech_wav), Some(silence_wav)) = (
            std::env::var_os("WHIXPI_LIVE_TEST_PARAKEET_DIR").map(PathBuf::from),
            std::env::var_os("WHIXPI_LIVE_TEST_ORT_DLL").map(PathBuf::from),
            std::env::var_os("WHIXPI_LIVE_TEST_WAV").map(PathBuf::from),
            std::env::var_os("WHIXPI_LIVE_TEST_SILENCE_WAV").map(PathBuf::from),
        ) else {
            return Ok(());
        };

        if !model_dir.join("encoder.int8.onnx").is_file()
            || !ort_dll.is_file()
            || !speech_wav.is_file()
            || !silence_wav.is_file()
        {
            return Ok(());
        }

        let mut cfg = ParakeetOnnxConfig::for_dir(model_dir);
        cfg.onnxruntime_dylib = Some(ort_dll);
        cfg.intra_threads = 4;

        let t_load = Instant::now();
        let mut engine = ParakeetOnnxEngine::load(cfg)?;
        let load_sec = t_load.elapsed().as_secs_f64();
        println!(
            "parakeet_load_sec={load_sec:.3} vocab={} blank_id={}",
            engine.vocab_size(),
            engine.blank_id()
        );

        let (sr, speech_samples) = read_wav_pcm16_mono_f32(&speech_wav, Some(15 * 16_000))?;
        assert_eq!(sr, SAMPLE_RATE_HZ);
        let speech_chunk = AudioChunk {
            start_sample: 0,
            sample_rate: sr,
            samples: speech_samples,
        };

        let t_run = Instant::now();
        let out = engine.transcribe_chunk(&speech_chunk, LanguageCode::Tr, ContentMode::Video)?;
        let run_sec = t_run.elapsed().as_secs_f64();
        println!(
            "ant1_15s: sec={run_sec:.3} rtf={:.4} words={} no_speech={:?} avg_lp={:?}",
            run_sec / 15.0,
            out.words.len(),
            out.no_speech_prob,
            out.avg_logprob
        );
        println!("ant1_15s_text: {}", out.text);
        if let Some(first5) = out.words.get(..5.min(out.words.len())) {
            for w in first5 {
                println!("  word#{} '{}' {:?}..{:?}", w.id, w.word, w.start, w.end);
            }
        }

        assert!(
            out.words.len() > 20,
            "expected >20 Turkish words in first 15s, got {}: {:?}",
            out.words.len(),
            out.text
        );
        let mut prev_start = 0.0_f64;
        for w in &out.words {
            if let (Some(s), Some(e)) = (w.start, w.end) {
                assert!(s.is_finite() && e.is_finite() && s <= e);
                assert!(s + 1e-6 >= prev_start);
                prev_start = s;
            }
        }

        let (sil_sr, silence_samples) = read_wav_pcm16_mono_f32(&silence_wav, None)?;
        assert_eq!(sil_sr, SAMPLE_RATE_HZ);
        let sil_chunk = AudioChunk {
            start_sample: 0,
            sample_rate: sil_sr,
            samples: silence_samples,
        };
        let sil_out = engine.transcribe_chunk(&sil_chunk, LanguageCode::Tr, ContentMode::Video)?;
        println!(
            "silence_10s: words={} no_speech={:?} text='{}'",
            sil_out.words.len(),
            sil_out.no_speech_prob,
            sil_out.text
        );
        assert!(sil_out.words.is_empty());
        assert_eq!(sil_out.no_speech_prob, Some(1.0));

        Ok(())
    }
}
