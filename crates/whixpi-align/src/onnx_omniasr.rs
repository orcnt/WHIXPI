//! Pure-Rust OmniASR CTC 300M INT8 forced aligner via `ort 2.0.0-rc.15` (`load-dynamic`).
//!
//! Uses Wav2Vec2 zero-mean unit-variance normalization, dynamic ONNX Runtime loading with
//! telemetry explicitly disabled, and column-pruned log-softmax + CTC Viterbi alignment so only
//! target token columns (plus blank) are materialized in memory.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use whixpi_core::{Result, SAMPLE_RATE_HZ, TimingStatus, WhixpiError, WordRecord};

use crate::phonetic_proxy::build_turkish_phonetic_proxies;
use crate::viterbi::{CtcAlignConfig, align_ctc_viterbi_compact};

const MODEL_FILENAME: &str = "model_quantized.onnx";
const VOCAB_FILENAME: &str = "vocab.json";
const MAX_WINDOW_SECONDS: usize = 30;
const MAX_WINDOW_SAMPLES: usize = MAX_WINDOW_SECONDS * SAMPLE_RATE_HZ as usize;
const MIN_WAV2VEC_SAMPLES: usize = 400;
const WINDOW_PAD_SEC: f64 = 0.1;

#[cfg(windows)]
const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(all(not(windows), not(target_os = "macos")))]
const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

static SHARED_ORT_ENV: Mutex<Option<Environment>> = Mutex::new(None);

/// Pure-Rust ONNX Runtime aligner for `omniasr-ctc-300m-int8`.
pub struct OmniAsrOnnxAligner {
    session: Session,
    char_vocab: HashMap<char, usize>,
    blank_id: usize,
    vocab_size: usize,
}

impl OmniAsrOnnxAligner {
    /// Loads `model_quantized.onnx` and `vocab.json` from `model_dir`.
    ///
    /// Resolves the ONNX Runtime shared library in order:
    /// 1. Explicit `ort_dylib` parameter (returns [`WhixpiError::ModelNotFound`] if missing).
    /// 2. `ORT_DYLIB_PATH` environment variable (returns [`WhixpiError::ModelNotFound`] if set and missing).
    /// 3. Sibling library in `model_dir` if present, otherwise default `ort::init()` discovery.
    pub fn load(model_dir: &Path, ort_dylib: Option<&Path>, intra_threads: usize) -> Result<Self> {
        let model_path = model_dir.join(MODEL_FILENAME);
        if !model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(format!(
                "{MODEL_FILENAME} not found in configured model directory"
            )));
        }

        let vocab_path = model_dir.join(VOCAB_FILENAME);
        if !vocab_path.is_file() {
            return Err(WhixpiError::ModelNotFound(format!(
                "{VOCAB_FILENAME} not found in configured model directory"
            )));
        }

        let resolved_dylib = resolve_ort_dylib(model_dir, ort_dylib)?;
        let env = get_or_init_ort_env(resolved_dylib.as_deref())?;
        Self::load_with_env(model_dir, &env, intra_threads)
    }

    /// Loads `model_quantized.onnx` and `vocab.json` using a caller-supplied shared ONNX Runtime
    /// [`Environment`].
    ///
    /// Required when running OmniASR alongside other ONNX models in the same process because
    /// `ort 2.0.0-rc.15` permits only one `Environment` per process.
    pub fn load_with_env(
        model_dir: &Path,
        env: &Environment,
        intra_threads: usize,
    ) -> Result<Self> {
        let model_path = model_dir.join(MODEL_FILENAME);
        if !model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(format!(
                "{MODEL_FILENAME} not found in configured model directory"
            )));
        }

        let vocab_path = model_dir.join(VOCAB_FILENAME);
        if !vocab_path.is_file() {
            return Err(WhixpiError::ModelNotFound(format!(
                "{VOCAB_FILENAME} not found in configured model directory"
            )));
        }

        let (char_vocab, blank_id, vocab_size) = load_vocab(&vocab_path)?;
        let threads = intra_threads.max(1);
        let session = Session::builder(env)
            .map_err(|_| {
                WhixpiError::Platform("failed to create OmniASR ONNX session builder".to_string())
            })?
            .with_intra_threads(threads)
            .map_err(|_| {
                WhixpiError::Platform("failed to set OmniASR ONNX thread count".to_string())
            })?
            .commit_from_file(&model_path)
            .map_err(|_| WhixpiError::ModelNotFound(format!("failed to load {MODEL_FILENAME}")))?;

        Ok(Self {
            session,
            char_vocab,
            blank_id,
            vocab_size,
        })
    }

    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.vocab_size
    }

    #[must_use]
    pub fn blank_id(&self) -> usize {
        self.blank_id
    }

    /// Force-aligns `words` against 16 kHz mono PCM `samples_16k` starting at `chunk_start_sec`.
    ///
    /// Long audio exceeding 30 seconds is split into <=30 s windows without splitting individual
    /// words across window boundaries. When a word cannot be aligned (empty phonetic proxy,
    /// insufficient frames, or unreachable CTC path), timestamps are never fabricated: the input
    /// word's existing ASR timing (or `None`) is preserved.
    pub fn align_words(
        &mut self,
        samples_16k: &[f32],
        chunk_start_sec: f64,
        words: &[WordRecord],
    ) -> Result<Vec<WordRecord>> {
        if !chunk_start_sec.is_finite() || chunk_start_sec < 0.0 {
            return Err(WhixpiError::InvalidInput(
                "chunk_start_sec must be a finite non-negative number".to_string(),
            ));
        }

        if words.is_empty() {
            return Ok(Vec::new());
        }

        if samples_16k.len() < MIN_WAV2VEC_SAMPLES {
            return Ok(reindex_preserved(words, 1));
        }

        if samples_16k.len() <= MAX_WINDOW_SAMPLES {
            return self.align_window(samples_16k, chunk_start_sec, words, 1);
        }

        let windows = plan_audio_windows(samples_16k.len(), chunk_start_sec, words);
        let mut out = Vec::with_capacity(words.len());
        let mut next_id = 1u32;

        for (sample_start, sample_end, word_range) in windows {
            let win_words = &words[word_range];
            if win_words.is_empty() {
                continue;
            }
            let win_start_sec = chunk_start_sec + sample_to_sec(sample_start);
            let win_samples = &samples_16k[sample_start..sample_end];

            let mut aligned = if win_samples.len() < MIN_WAV2VEC_SAMPLES {
                reindex_preserved(win_words, next_id)
            } else {
                self.align_window(win_samples, win_start_sec, win_words, next_id)?
            };
            next_id = next_id.saturating_add(u32::try_from(aligned.len()).unwrap_or(0));
            out.append(&mut aligned);
        }

        Ok(out)
    }

    fn align_window(
        &mut self,
        window_samples: &[f32],
        window_start_sec: f64,
        words: &[WordRecord],
        start_id: u32,
    ) -> Result<Vec<WordRecord>> {
        let display_words: Vec<String> = words.iter().map(|w| w.word.clone()).collect();
        let selected_tokens =
            collect_target_tokens(&display_words, &self.char_vocab, self.blank_id);

        // Only blank token selected means no word had alignable phonetic tokens.
        if selected_tokens.len() <= 1 {
            return Ok(reindex_preserved(words, start_id));
        }

        let mut token_to_col = HashMap::with_capacity(selected_tokens.len());
        for (col, &tid) in selected_tokens.iter().enumerate() {
            token_to_col.insert(tid, col);
        }

        let normalized = normalize_wav2vec2(window_samples);
        let input_tensor =
            Tensor::from_array(([1_usize, normalized.len()], normalized)).map_err(|e| {
                WhixpiError::Platform(format!("failed to create OmniASR input tensor: {e}"))
            })?;

        let outputs = self
            .session
            .run(ort::inputs!["input_values" => input_tensor])
            .map_err(|e| WhixpiError::Platform(format!("OmniASR ONNX inference failed: {e}")))?;

        let logits_val = outputs.get("logits").ok_or_else(|| {
            WhixpiError::Platform("OmniASR ONNX model missing 'logits' output tensor".to_string())
        })?;
        let (shape, data) = logits_val.try_extract_tensor::<f32>().map_err(|e| {
            WhixpiError::Platform(format!("failed to extract OmniASR logits tensor: {e}"))
        })?;

        if shape.len() != 3 || shape[0] != 1 {
            return Err(WhixpiError::Platform(format!(
                "unexpected OmniASR logits shape: {:?}",
                &**shape
            )));
        }

        let num_frames = usize::try_from(shape[1]).map_err(|_| {
            WhixpiError::Platform("negative frame count in OmniASR logits".to_string())
        })?;
        let vocab_dim = usize::try_from(shape[2]).map_err(|_| {
            WhixpiError::Platform("negative vocab size in OmniASR logits".to_string())
        })?;

        if vocab_dim != self.vocab_size {
            return Err(WhixpiError::Platform(format!(
                "OmniASR vocab mismatch: vocab.json has {}, logits has {vocab_dim}",
                self.vocab_size
            )));
        }
        if num_frames == 0 {
            return Ok(reindex_preserved(words, start_id));
        }

        let expected_len = num_frames.checked_mul(vocab_dim).ok_or_else(|| {
            WhixpiError::Platform("OmniASR logits tensor size overflow".to_string())
        })?;
        if data.len() != expected_len {
            return Err(WhixpiError::Platform(format!(
                "OmniASR logits element count mismatch: expected {expected_len}, got {}",
                data.len()
            )));
        }

        let pruned_log_probs =
            compute_pruned_log_softmax(data, num_frames, vocab_dim, &selected_tokens);

        let window_duration_sec = sample_to_sec(window_samples.len());
        let frame_duration_sec = window_duration_sec / (num_frames as f64);

        let config = CtcAlignConfig {
            blank_id: self.blank_id,
            frame_duration_sec,
            chunk_start_sec: window_start_sec,
        };

        let aligned = match align_ctc_viterbi_compact(
            &pruned_log_probs,
            &token_to_col,
            &self.char_vocab,
            &display_words,
            config,
        ) {
            Ok(records) => records,
            Err(WhixpiError::TimingContractViolation(_)) => {
                return Ok(reindex_preserved(words, start_id));
            }
            Err(err) => return Err(err),
        };

        let mut merged = Vec::with_capacity(words.len());
        for (idx, (orig, cand)) in words.iter().zip(aligned).enumerate() {
            let id = start_id.saturating_add(u32::try_from(idx).unwrap_or(0));
            if cand.timing_status == TimingStatus::Timed
                && cand.start.is_some()
                && cand.end.is_some()
            {
                merged.push(WordRecord::from_raw(
                    id,
                    orig.word.clone(),
                    cand.start,
                    cand.end,
                    cand.alignment_score,
                ));
            } else {
                let mut kept = orig.clone();
                kept.id = id;
                merged.push(kept);
            }
        }

        Ok(merged)
    }
}

fn resolve_ort_dylib(model_dir: &Path, explicit: Option<&Path>) -> Result<Option<PathBuf>> {
    if let Some(dll_path) = explicit {
        if !dll_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "configured ONNX Runtime shared library was not found".to_string(),
            ));
        }
        return Ok(Some(dll_path.to_path_buf()));
    }

    if let Some(env_val) = std::env::var_os("ORT_DYLIB_PATH")
        && !env_val.is_empty()
    {
        let env_path = PathBuf::from(env_val);
        if !env_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "ORT_DYLIB_PATH points to missing library".to_string(),
            ));
        }
        return Ok(Some(env_path));
    }

    let sibling = model_dir.join(ORT_DYLIB_NAME);
    if sibling.is_file() {
        return Ok(Some(sibling));
    }

    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let exe_sibling = exe_dir.join(ORT_DYLIB_NAME);
        if exe_sibling.is_file() {
            return Ok(Some(exe_sibling));
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join(ORT_DYLIB_NAME);
            if candidate.is_file() {
                return Ok(Some(candidate));
            }
        }
    }

    Ok(None)
}

fn get_or_init_ort_env(dylib_path: Option<&Path>) -> Result<Environment> {
    let mut guard = SHARED_ORT_ENV.lock().map_err(|_| {
        WhixpiError::Platform("ONNX Runtime environment mutex poisoned".to_string())
    })?;

    if let Some(existing) = guard.as_ref() {
        return Ok(existing.clone());
    }

    let path = dylib_path.ok_or_else(|| {
        WhixpiError::ModelNotFound(
            "ONNX Runtime shared library not found for OmniASR aligner".to_string(),
        )
    })?;
    let builder = ort::init_from(path).map_err(|_| {
        WhixpiError::ModelNotFound(
            "failed to dynamically load ONNX Runtime library for OmniASR aligner".to_string(),
        )
    })?;

    let env = builder
        .with_name("whixpi-align")
        .with_telemetry(false)
        .build()
        .map_err(|_| {
            WhixpiError::ModelNotFound(
                "failed to initialize ONNX Runtime environment for OmniASR aligner".to_string(),
            )
        })?;

    *guard = Some(env.clone());
    Ok(env)
}

fn load_vocab(vocab_path: &Path) -> Result<(HashMap<char, usize>, usize, usize)> {
    let raw = fs::read_to_string(vocab_path)?;
    let token_map: HashMap<String, usize> = serde_json::from_str(&raw)
        .map_err(|e| WhixpiError::InvalidInput(format!("invalid OmniASR {VOCAB_FILENAME}: {e}")))?;

    if token_map.is_empty() {
        return Err(WhixpiError::InvalidInput(format!(
            "OmniASR {VOCAB_FILENAME} is empty"
        )));
    }

    let blank_id = token_map.get("<pad>").copied().unwrap_or(0);
    let max_id = token_map.values().copied().max().unwrap_or(0);
    let vocab_size = max_id
        .checked_add(1)
        .ok_or_else(|| WhixpiError::InvalidInput("OmniASR vocab id overflow".to_string()))?;

    if blank_id >= vocab_size {
        return Err(WhixpiError::InvalidInput(format!(
            "OmniASR blank_id ({blank_id}) out of range for vocab size {vocab_size}"
        )));
    }

    let mut char_vocab = HashMap::new();
    for (token, id) in &token_map {
        let mut chars = token.chars();
        if let Some(ch) = chars.next()
            && chars.next().is_none()
        {
            char_vocab.insert(ch, *id);
        }
    }

    // Map ASCII space to Wav2Vec2 word separator '|' when multi-word phonetic proxies occur.
    if let Some(&sep_id) = token_map.get("|") {
        char_vocab.entry(' ').or_insert(sep_id);
    }

    Ok((char_vocab, blank_id, vocab_size))
}

fn collect_target_tokens(
    display_words: &[String],
    char_vocab: &HashMap<char, usize>,
    blank_id: usize,
) -> Vec<usize> {
    let mut set = BTreeSet::new();
    set.insert(blank_id);

    let proxies = build_turkish_phonetic_proxies(display_words);
    for proxy in &proxies {
        for ch in proxy.proxy_text.chars() {
            if let Some(&tid) = char_vocab.get(&ch) {
                set.insert(tid);
            }
        }
    }

    set.into_iter().collect()
}

fn normalize_wav2vec2(samples: &[f32]) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }

    let n = samples.len() as f64;
    let mut sum = 0.0_f64;
    for &s in samples {
        if s.is_finite() {
            sum += f64::from(s);
        }
    }
    let mean = sum / n;

    let mut var_sum = 0.0_f64;
    for &s in samples {
        let v = if s.is_finite() { f64::from(s) } else { 0.0 };
        let diff = v - mean;
        var_sum += diff * diff;
    }
    let std = (var_sum / n).sqrt();
    let denom = std + 1e-7;

    samples
        .iter()
        .map(|&s| {
            let v = if s.is_finite() { f64::from(s) } else { 0.0 };
            ((v - mean) / denom) as f32
        })
        .collect()
}

/// Logits more than `24.0` below the per-frame maximum contribute at most
/// `10_288 * exp(-24) ≈ 3.9e-7` to `sum_exp`, below `f32` log-probability precision.
/// Skipping `exp()` for those deep-tail tokens avoids ~99% of transcendental math
/// calls while keeping Viterbi forced alignment numerically identical.
const LOG_SOFTMAX_EXP_CUTOFF: f32 = 24.0;

fn compute_pruned_log_softmax(
    logits: &[f32],
    num_frames: usize,
    vocab_size: usize,
    selected_tokens: &[usize],
) -> Vec<Vec<f32>> {
    let k = selected_tokens.len();
    let mut pruned = Vec::with_capacity(num_frames);

    for t in 0..num_frames {
        let row_start = t * vocab_size;
        let row = &logits[row_start..row_start + vocab_size];

        let mut max_val = f32::NEG_INFINITY;
        for &val in row {
            if val.is_finite() && val > max_val {
                max_val = val;
            }
        }

        if !max_val.is_finite() {
            pruned.push(vec![-30.0_f32; k]);
            continue;
        }

        let max_f64 = f64::from(max_val);
        let cutoff = max_val - LOG_SOFTMAX_EXP_CUTOFF;
        let mut sum_exp = 0.0_f64;
        for &val in row {
            if val >= cutoff && val.is_finite() {
                sum_exp += (f64::from(val) - max_f64).exp();
            }
        }
        let log_norm = max_f64 + sum_exp.ln();

        let mut compact_row = Vec::with_capacity(k);
        for &tid in selected_tokens {
            let val = row.get(tid).copied().unwrap_or(f32::NEG_INFINITY);
            if val.is_finite() {
                compact_row.push((f64::from(val) - log_norm) as f32);
            } else {
                compact_row.push(-30.0_f32);
            }
        }
        pruned.push(compact_row);
    }

    pruned
}

fn plan_audio_windows(
    total_samples: usize,
    chunk_start_sec: f64,
    words: &[WordRecord],
) -> Vec<(usize, usize, std::ops::Range<usize>)> {
    let total_dur = sample_to_sec(total_samples);
    let has_any_timing = words.iter().any(|w| w.start.is_some() || w.end.is_some());

    if !has_any_timing {
        return plan_fixed_windows(total_samples, words.len());
    }

    let mut windows = Vec::new();
    let mut w_idx = 0usize;
    let mut prev_sample_end = 0usize;

    while w_idx < words.len() {
        let win_word_start = w_idx;
        let first_sec = words[w_idx]
            .start
            .or(words[w_idx].end)
            .map(|t| (t - chunk_start_sec - WINDOW_PAD_SEC).clamp(0.0, total_dur))
            .unwrap_or_else(|| sample_to_sec(prev_sample_end));
        let mut sample_start = sec_to_sample(first_sec, total_samples);
        if sample_start < prev_sample_end && prev_sample_end < total_samples {
            sample_start = prev_sample_end;
        }
        let max_sample_end = sample_start
            .saturating_add(MAX_WINDOW_SAMPLES)
            .min(total_samples);
        let max_rel_end_sec = sample_to_sec(max_sample_end);

        let mut last_end_sec = sample_to_sec(sample_start);
        let mut window_has_timed = false;
        if let Some(first_abs_end) = words[w_idx].end.or(words[w_idx].start) {
            let rel_end = (first_abs_end - chunk_start_sec)
                .max(0.0)
                .min(max_rel_end_sec);
            last_end_sec = last_end_sec.max(rel_end);
            window_has_timed = true;
        }
        w_idx += 1;

        while w_idx < words.len() {
            let word_end_opt = words[w_idx].end.or(words[w_idx].start);
            match word_end_opt {
                Some(abs_end) => {
                    let rel_end = (abs_end - chunk_start_sec).max(0.0);
                    if rel_end <= max_rel_end_sec {
                        last_end_sec = last_end_sec.max(rel_end);
                        window_has_timed = true;
                        w_idx += 1;
                    } else {
                        break;
                    }
                }
                None => {
                    // Attach untimed word to the current window if there is still headroom.
                    w_idx += 1;
                }
            }
        }

        // Never trap untimed-only leading words on >30s audio inside a fabricated
        // `0.0..WINDOW_PAD_SEC` sliver; emit an empty sample span so `align_words`
        // preserves their untimed status verbatim instead of fabricating timestamps.
        if !window_has_timed {
            windows.push((sample_start, sample_start, win_word_start..w_idx));
            continue;
        }

        let sample_end = if w_idx == words.len() {
            max_sample_end
        } else {
            let padded = (last_end_sec + WINDOW_PAD_SEC).clamp(0.0, max_rel_end_sec);
            let next_start = words[w_idx]
                .start
                .map(|t| sec_to_sample((t - chunk_start_sec).max(0.0), total_samples))
                .unwrap_or(max_sample_end);
            sec_to_sample(padded, total_samples)
                .min(max_sample_end)
                .min(next_start.max(sample_start + 1))
        };

        let bounded_end = sample_end.max(sample_start).min(max_sample_end);
        windows.push((sample_start, bounded_end, win_word_start..w_idx));
        prev_sample_end = bounded_end;
    }

    windows
}

fn plan_fixed_windows(
    total_samples: usize,
    word_count: usize,
) -> Vec<(usize, usize, std::ops::Range<usize>)> {
    let num_windows = total_samples.div_ceil(MAX_WINDOW_SAMPLES).max(1);
    let mut windows = Vec::with_capacity(num_windows);
    let mut word_cursor = 0usize;

    for i in 0..num_windows {
        let sample_start = i * MAX_WINDOW_SAMPLES;
        let sample_end = ((i + 1) * MAX_WINDOW_SAMPLES).min(total_samples);
        let word_end = if i + 1 == num_windows {
            word_count
        } else {
            let frac_end =
                ((sample_end as f64 / total_samples as f64) * word_count as f64).round() as usize;
            frac_end.clamp(word_cursor, word_count)
        };
        windows.push((sample_start, sample_end, word_cursor..word_end));
        word_cursor = word_end;
    }

    windows
}

fn reindex_preserved(words: &[WordRecord], start_id: u32) -> Vec<WordRecord> {
    words
        .iter()
        .enumerate()
        .map(|(idx, w)| {
            let mut kept = w.clone();
            kept.id = start_id.saturating_add(u32::try_from(idx).unwrap_or(0));
            kept
        })
        .collect()
}

fn sample_to_sec(samples: usize) -> f64 {
    (samples as f64) / f64::from(SAMPLE_RATE_HZ)
}

fn sec_to_sample(sec: f64, total_samples: usize) -> usize {
    let raw = (sec * f64::from(SAMPLE_RATE_HZ)).round();
    if !raw.is_finite() || raw <= 0.0 {
        0
    } else {
        (raw as usize).min(total_samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_pcm16_wav_mono_16k_prefix(
        path: &Path,
        max_samples: usize,
    ) -> std::result::Result<Vec<f32>, Box<dyn std::error::Error>> {
        let bytes = fs::read(path)?;
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err("not a valid RIFF/WAVE file".into());
        }

        let mut offset = 12usize;
        let mut channels = 0u16;
        let mut sample_rate = 0u32;
        let mut bits_per_sample = 0u16;
        let mut data_slice: Option<&[u8]> = None;

        while offset + 8 <= bytes.len() {
            let chunk_id = &bytes[offset..offset + 4];
            let chunk_size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            let payload_start = offset + 8;
            let payload_end = payload_start
                .checked_add(chunk_size)
                .ok_or("WAV chunk overflow")?;
            if payload_end > bytes.len() {
                return Err("truncated WAV chunk".into());
            }

            if chunk_id == b"fmt " && chunk_size >= 16 {
                let audio_format =
                    u16::from_le_bytes([bytes[payload_start], bytes[payload_start + 1]]);
                if audio_format != 1 {
                    return Err("fixture WAV must be PCM".into());
                }
                channels = u16::from_le_bytes([bytes[payload_start + 2], bytes[payload_start + 3]]);
                sample_rate = u32::from_le_bytes([
                    bytes[payload_start + 4],
                    bytes[payload_start + 5],
                    bytes[payload_start + 6],
                    bytes[payload_start + 7],
                ]);
                bits_per_sample =
                    u16::from_le_bytes([bytes[payload_start + 14], bytes[payload_start + 15]]);
            } else if chunk_id == b"data" {
                data_slice = Some(&bytes[payload_start..payload_end]);
                break;
            }

            offset = payload_end + (chunk_size % 2);
        }

        if channels != 1 || sample_rate != SAMPLE_RATE_HZ || bits_per_sample != 16 {
            return Err("fixture WAV must be 16 kHz mono PCM16".into());
        }
        let pcm = data_slice.ok_or("WAV missing data chunk")?;
        let total_samples = pcm.len() / 2;
        let take_samples = total_samples.min(max_samples);

        let mut out = Vec::with_capacity(take_samples);
        for i in 0..take_samples {
            let s = i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]);
            out.push(f32::from(s) / 32768.0);
        }
        Ok(out)
    }

    #[test]
    fn plan_audio_windows_includes_first_word_end_and_handles_jitter() {
        let total_samples = 40 * SAMPLE_RATE_HZ as usize;
        let single_word_window = vec![
            WordRecord::from_raw(1, "merhaba".to_string(), Some(1.0), Some(2.0), None),
            WordRecord::from_raw(2, "sonra".to_string(), Some(35.0), Some(36.0), None),
        ];
        let windows = plan_audio_windows(total_samples, 0.0, &single_word_window);
        assert_eq!(windows.len(), 2);
        assert!(
            sample_to_sec(windows[0].1) >= 2.0,
            "first window must include first word end: {:?}",
            windows[0]
        );

        let jitter_words = vec![
            WordRecord::from_raw(1, "bir".to_string(), Some(1.0), Some(5.0), None),
            WordRecord::from_raw(2, "iki".to_string(), Some(4.7), Some(4.8), None),
            WordRecord::from_raw(3, "uc".to_string(), Some(35.0), Some(36.0), None),
        ];
        let jitter_windows = plan_audio_windows(total_samples, 0.0, &jitter_words);
        assert_eq!(jitter_windows.len(), 2);
        assert!(
            sample_to_sec(jitter_windows[0].1) >= 5.0,
            "window end must not regress on timestamp jitter: {:?}",
            jitter_windows[0]
        );
    }

    #[test]
    fn plan_audio_windows_never_traps_leading_untimed_words_in_fabricated_sliver() {
        let total_samples = 45 * SAMPLE_RATE_HZ as usize;
        let words = vec![
            WordRecord::from_raw(1, "zamansız".to_string(), None, None, None),
            WordRecord::from_raw(2, "sonra".to_string(), Some(35.0), Some(36.0), None),
        ];
        let windows = plan_audio_windows(total_samples, 0.0, &words);
        assert_eq!(windows.len(), 2);
        // Leading untimed word gets 0 samples (< MIN_WAV2VEC_SAMPLES), so `align_words`
        // preserves `None` rather than fabricating a timestamp in `0.0..0.1s`.
        assert_eq!(windows[0].0, windows[0].1);
        assert_eq!(windows[0].2, 0..1);
        assert!(windows[0].1 - windows[0].0 < MIN_WAV2VEC_SAMPLES);
        assert_eq!(windows[1].2, 1..2);
        assert!(sample_to_sec(windows[1].0) >= 34.8);
        assert!(sample_to_sec(windows[1].1) >= 36.0);
    }

    #[test]
    fn missing_model_dir_returns_model_not_found() {
        let missing = Path::new("definitely_missing_omniasr_model_dir");
        let err = OmniAsrOnnxAligner::load(missing, None, 1);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
    }

    #[test]
    fn normalize_and_pruned_log_softmax_handle_silence_and_match_full_softmax() {
        let silence = vec![0.0_f32; 16];
        let norm_silence = normalize_wav2vec2(&silence);
        assert!(norm_silence.iter().all(|x| x.is_finite() && *x == 0.0));

        let logits = vec![1.0_f32, 2.0, 3.0, 4.0, 0.5, 1.5, 2.5, 3.5];
        let selected = vec![0_usize, 3];
        let pruned = compute_pruned_log_softmax(&logits, 2, 4, &selected);
        assert_eq!(pruned.len(), 2);
        let row0_denom: f64 = [1.0_f64, 2.0, 3.0, 4.0]
            .iter()
            .map(|v| (v - 4.0).exp())
            .sum();
        let expected_0 = (1.0_f64 - (4.0 + row0_denom.ln())) as f32;
        let expected_3 = (4.0_f64 - (4.0 + row0_denom.ln())) as f32;
        assert!((pruned[0][0] - expected_0).abs() < 1e-5);
        assert!((pruned[0][1] - expected_3).abs() < 1e-5);
    }

    #[test]
    fn pruned_log_softmax_cutoff_matches_full_log_softmax_on_large_vocab() {
        let vocab_size = 10_288_usize;
        let mut logits = vec![-28.0_f32; vocab_size];
        // Realistic CTC peaks plus boundary logits around the 24.0 cutoff.
        logits[0] = 9.5;
        logits[42] = 6.2;
        logits[128] = 1.0;
        logits[512] = -14.4;
        logits[1024] = -14.6;
        logits[4096] = f32::NAN;
        logits[8192] = f32::NEG_INFINITY;

        let selected = vec![0_usize, 42, 128, 512, 1024, 2048, 4096, 8192];
        let pruned = compute_pruned_log_softmax(&logits, 1, vocab_size, &selected);
        assert_eq!(pruned.len(), 1);

        // Reference full exact f64 log-softmax without cutoff.
        let max_f64 = 9.5_f64;
        let full_sum: f64 = logits
            .iter()
            .filter(|v| v.is_finite())
            .map(|&v| (f64::from(v) - max_f64).exp())
            .sum();
        let full_log_norm = max_f64 + full_sum.ln();

        for (out_idx, &tid) in selected.iter().enumerate() {
            let v = logits[tid];
            let expected = if v.is_finite() {
                (f64::from(v) - full_log_norm) as f32
            } else {
                -30.0_f32
            };
            let diff = (pruned[0][out_idx] - expected).abs();
            assert!(
                diff < 1e-5,
                "token {tid} diverged from exact log_softmax by {diff} (got {}, expected {expected})",
                pruned[0][out_idx]
            );
        }
    }

    #[test]
    fn live_aligns_turkish_first_10s_with_omniasr_int8()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let (Some(model_dir), Some(ort_dll), Some(wav_path)) = (
            std::env::var_os("WHIXPI_LIVE_TEST_OMNIASR_DIR").map(PathBuf::from),
            std::env::var_os("WHIXPI_LIVE_TEST_ORT_DLL").map(PathBuf::from),
            std::env::var_os("WHIXPI_LIVE_TEST_WAV").map(PathBuf::from),
        ) else {
            return Ok(());
        };
        let model_file = model_dir.join(MODEL_FILENAME);

        if !model_file.is_file() || !ort_dll.is_file() || !wav_path.is_file() {
            return Ok(());
        }

        let samples_10s = read_pcm16_wav_mono_16k_prefix(&wav_path, 10 * SAMPLE_RATE_HZ as usize)?;
        assert_eq!(samples_10s.len(), 10 * SAMPLE_RATE_HZ as usize);

        let mut aligner = OmniAsrOnnxAligner::load(&model_dir, Some(&ort_dll), 4)?;
        let raw_words = [
            "Efendim,",
            "merhabalar,",
            "hoş",
            "geldiniz.",
            "Bugün",
            "sizinle",
            "birlikte",
            "yapay",
            "zekaya",
            "giriş",
            "serisinin",
            "mi",
            "diyelim",
            "artık?",
            "Üçüncü",
        ];
        let input_words: Vec<WordRecord> = raw_words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                WordRecord::from_raw(
                    u32::try_from(i + 1).unwrap_or(u32::MAX),
                    (*w).to_string(),
                    None,
                    None,
                    None,
                )
            })
            .collect();

        let aligned = aligner.align_words(&samples_10s, 0.0, &input_words)?;
        assert_eq!(aligned.len(), raw_words.len());

        let mut prev_start = -1.0_f64;
        let mut prev_end = 0.0_f64;
        println!("OmniASR live alignment table (15 words over 10s):");
        for w in &aligned {
            let start = w.start.ok_or("missing aligned start")?;
            let end = w.end.ok_or("missing aligned end")?;
            let score = w.alignment_score.ok_or("missing alignment score")?;
            println!(
                "  {:>2}. {:<14} {:.3}s .. {:.3}s  score={:.3}  status={}",
                w.id,
                w.word,
                start,
                end,
                score,
                w.timing_status.as_str()
            );
            assert_eq!(w.timing_status, TimingStatus::Timed);
            assert!(start >= 0.0 && end <= 10.0, "out of 0..10s bounds: {w:?}");
            assert!(end > start, "non-positive duration: {w:?}");
            assert!(start >= prev_start, "start not monotonic: {w:?}");
            assert!(start >= prev_end - 1e-6, "overlapping words: {w:?}");
            assert!(score > 0.0, "alignment_score must be positive: {w:?}");
            prev_start = start;
            prev_end = end;
        }

        Ok(())
    }
}
