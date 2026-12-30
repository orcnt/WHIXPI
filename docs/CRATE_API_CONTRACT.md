# WHIXPI Crate API Contract (`v1.0.0` Public Workspace Reference)

Public Rust crate boundaries and shared symbol signatures across the 15-crate WHIXPI workspace
and the `whixpi-desktop` Tauri v2 backend.

## 0. `whixpi-core` (Phase 4 Additions)
- `pub struct TimingOverrides` (`whixpi_core::TimingOverrides`, `whixpi_core::mode::TimingOverrides`):
  - Optional per-run overrides layered over `ModePreset` (`#[serde(default, skip_serializing_if = "Option::is_none")]`):
    - `pub bridge_ms: Option<u64>` (clamped `0..=5_000` ms; `0` disables sentence bridging)
    - `pub word_bridge_ms: Option<u64>` (clamped `0..=5_000` ms; `0` disables word bridging)
    - `pub base_limit: Option<usize>` (clamped `10..=2_000`; updates `subtitle_max_cpl` only when `Some(_)`)
    - `pub max_lines: Option<usize>` (clamped `0..=20`; `0` = unlimited/RAW, `1` = single-line/Reels, `2` = Netflix 2-line)
    - `pub max_words: Option<usize>` (`Some(0)` = unlimited, `Some(n)` = max `n` words per cue)
- `impl ModePreset`: `pub fn with_overrides(&self, overrides: &TimingOverrides) -> ModePreset`
- `ValidationSummary` invariant (v1 parity): `timed_words + untimed_words == total_words`; `invalid_timing_words` is a subset of `untimed_words`.

## 1. `whixpi-platform` (`c1-platform-log`)
- `pub fn harden_process_startup() -> whixpi_core::Result<()>` (calls `SetDefaultDllDirectories` + `WerSetFlags(NOHEAP)` on Windows)
- `pub struct ExecutionKeepAwake` (RAII `PowerCreateRequest` / `Drop` clears it): `pub fn acquire(reason: &str) -> whixpi_core::Result<Self>`
- `pub struct EngineMutexGuard` (RAII `CreateMutexW(Local\WhixpiEngineGpuLock)` handling `WAIT_ABANDONED`): `pub fn try_acquire() -> whixpi_core::Result<Self>`
- `pub struct ChildJobObject` (`KILL_ON_JOB_CLOSE`): `pub fn new() -> whixpi_core::Result<Self>`, `pub fn assign_process(&self, child: &std::process::Child) -> whixpi_core::Result<()>`
- `pub fn atomic_write_with_retry(path: &std::path::Path, bytes: &[u8]) -> whixpi_core::Result<()>` (retries Windows `32`/`5`, writes `.tmp` + `.bak`)
- `pub fn check_free_disk_space(dir: &std::path::Path, required_bytes: u64) -> whixpi_core::Result<u64>` (`fs4`)
- `pub fn query_system_info() -> SystemHardwareInfo` (`os_version`, `cpu_cores`, `total_ram_mb`, `gpu_name`, `free_vram_mb`, `total_vram_mb`, `is_portable_mode`)
- `pub fn app_data_dirs() -> whixpi_core::Result<AppPaths>` (`config_dir`, `models_dir`, `logs_dir`, `cache_dir`, `portable: bool`)
- `pub fn load_app_config(paths: &AppPaths) -> whixpi_core::Result<whixpi_core::AppConfig>`
- `pub fn save_app_config(paths: &AppPaths, cfg: &whixpi_core::AppConfig) -> whixpi_core::Result<()>`
- `pub fn load_security_config(paths: &AppPaths) -> whixpi_core::Result<whixpi_core::SecurityConfig>`
- `pub fn save_security_config_human_only(paths: &AppPaths, cfg: &whixpi_core::SecurityConfig) -> whixpi_core::Result<()>`

## 2. `whixpi-log` (`c1-platform-log`)
- `pub fn sanitize_line(input: &str) -> String` (redacts username, `%USERPROFILE%`, drive/UNC paths, tokens, caps length <= 1024)
- `pub struct SanitizingRollingWriter` (`5 MiB x 5`, non-cascading rotation, 14-day prune, `std::io::Write`): `pub fn new(logs_dir: std::path::PathBuf) -> whixpi_core::Result<Self>`
- `pub fn init_logging(logs_dir: &std::path::Path, level: whixpi_core::LogLevel) -> whixpi_core::Result<()>` (installs tracing + sanitized panic hook)
- `pub fn purge_all_logs(logs_dir: &std::path::Path) -> whixpi_core::Result<usize>`
- `pub fn build_diagnostic_bundle(logs_dir: &std::path::Path, app_version: &str, hardware_summary: &str, models_summary: &str) -> whixpi_core::Result<String>`

## 3. `whixpi-security` (`c2-sec-models`)
- `pub struct AllowedRootsGuard` (backed by `cap-std >= 4.0.3` `Dir` handles; rejects `..`, ADS `:`, reserved Win32 names `CON/NUL/PRN/AUX/COM1..9/LPT1..9`, symlink/junction escapes):
  - `pub fn new(roots: &[String]) -> whixpi_core::Result<Self>`
  - `pub fn verify_input_path(&self, path: &std::path::Path) -> whixpi_core::Result<std::path::PathBuf>`
  - `pub fn verify_output_dir(&self, path: &std::path::Path) -> whixpi_core::Result<std::path::PathBuf>`
- `pub fn sanitize_output_stem(raw: &str) -> whixpi_core::Result<String>`
- `pub fn verify_download_url(url: &str, hf_endpoint_override: Option<&str>) -> whixpi_core::Result<()>` (HTTPS only, allowlisted hosts, 40-char commit SHA check for HF, rejects `.pt/.pth/.pkl/.ckpt`)
- `pub fn verify_sha256_file(path: &std::path::Path, expected_hex: &str) -> whixpi_core::Result<String>`
- `pub fn verify_minisign_bytes(public_key: &str, signature_text: &str, payload: &[u8]) -> whixpi_core::Result<()>`

## 4. `whixpi-models` (`c2-sec-models`)
- `pub enum LicenseBadge { Green, Yellow }`
- `pub struct ModelFileSpec { pub relative_path: String, pub url: String, pub bytes: u64, pub sha256: String }`
- `pub struct ModelCatalogEntry { pub id: String, pub display_name: String, pub kind: String, pub license_id: String, pub badge: LicenseBadge, pub min_free_vram_mb: u64, pub files: Vec<ModelFileSpec> }`
- `pub struct ModelStatus { pub id: String, pub display_name: String, pub kind: String, pub license_id: String, pub badge: LicenseBadge, pub installed: bool, pub verified: bool, pub pinned: bool, pub total_bytes: u64 }`
- `pub fn builtin_catalog() -> Vec<ModelCatalogEntry>`
- `pub struct ModelManager`:
  - `pub fn new(models_dir: std::path::PathBuf, hf_endpoint_override: Option<String>) -> Self`
  - `pub fn list_status(&self) -> Vec<ModelStatus>`
  - `pub fn verify_model(&self, model_id: &str) -> whixpi_core::Result<bool>`
  - `pub async fn download_model(&self, model_id: &str, accept_license_id: Option<&str>) -> whixpi_core::Result<std::path::PathBuf>`
  - `pub fn remove_model(&self, model_id: &str) -> whixpi_core::Result<()>`

## 5. `whixpi-audio` (`c3-audio-vad`)
- `pub fn probe_media(path: &std::path::Path) -> whixpi_core::Result<whixpi_core::MediaProbe>`
- `pub fn decode_to_16k_mono(path: &std::path::Path, mode: whixpi_core::ContentMode) -> whixpi_core::Result<(whixpi_core::AudioChunk, whixpi_core::MediaProbe)>`
- `pub fn detect_ffmpeg_source() -> (&'static str, Option<std::path::PathBuf>)` (returns `"bundled" | "system_path" | "symphonia_native"`)
- `whixpi_audio::ffmpeg::FfmpegDecodeOptions` *(Phase 4, submodule `ffmpeg`)*:
  - `pub center_channel_boost: bool` (selects `FC_CENTER_PAN_FILTER` = `"pan=mono|c0=0.5*FC+0.25*FL+0.25*FR"` when input has `>= 6` channels)
  - `pub input_channels: Option<u16>`
  - `pub timeout: std::time::Duration` (default `DEFAULT_FFMPEG_TIMEOUT = 15 * 60 s`; `DEFAULT_FFPROBE_TIMEOUT = 30 s`)
- `whixpi_audio::ffmpeg::decode_with_ffmpeg_with_options(path: &std::path::Path, ffmpeg_exe: &std::path::Path, options: FfmpegDecodeOptions) -> whixpi_core::Result<whixpi_core::AudioChunk>` (wrapped in `ChildJobObject`, bounded pipe draining, wall-clock timeout)
- `whixpi_audio::ffmpeg::probe_with_ffprobe_timeout(path: &std::path::Path, ffprobe_exe: &std::path::Path, backend_label: &str, timeout: std::time::Duration) -> whixpi_core::Result<whixpi_core::MediaProbe>`

## 6. `whixpi-vad` (`c3-audio-vad`)
- `pub struct EnergyVad` (implements `whixpi_core::VadEngine`; fallback when Silero ONNX not yet downloaded)
- `pub struct SileroVad` (implements `whixpi_core::VadEngine`; loads `silero_vad.onnx` via `ort` when present)
- `pub struct HallucinationShield` (4-layer filter: silence/no_speech_prob, repeated n-grams, known TR/YouTube phantom phrases like `"Altyazı M.K."` / isolated `"şey."` on silence, impossible CPS):
  - `pub fn filter_words(words: Vec<whixpi_core::WordRecord>, speech_segments: &[whixpi_core::SpeechSegment], no_speech_prob: Option<f32>) -> (Vec<whixpi_core::WordRecord>, Vec<whixpi_core::WarningRecord>)`

## 7. `whixpi-nlp` (`c4-nlp-timing`)
- `pub fn normalize_word_sequence(words: &[whixpi_core::WordRecord], mode: whixpi_core::ContentMode, glossary: &[whixpi_core::GlossaryEntry]) -> Vec<whixpi_core::WordRecord>` *(Phase 4)* — multi-word glossary (longest-match, `N->1`/`N->M` span preservation), single-word glossary with Turkish apostrophe suffixes & NFC/`I\u{0307}` safety, unambiguous lexicalized `ki` joins (`"madem", "ki"` -> `"mademki"`), narrow Turkish ITN (`"yüzde", "yirmi"` -> `"%20"`, `"yirmi", "dolar"` -> `["20", "dolar"]`), and mode-aware spelling/colloquial fixes without leaking whitespace into `WordRecord.word`.
- `pub struct TurkishNlpEngine` (implements `whixpi_core::PunctuationEngine`):
  - `pub const fn new() -> Self`
  - `pub fn apply_glossary(text: &str, glossary: &[whixpi_core::GlossaryEntry]) -> String`
  - `pub fn normalize_turkish_text(text: &str, mode: whixpi_core::ContentMode, glossary: &[whixpi_core::GlossaryEntry]) -> String`
  - `pub fn normalize_word_records(&self, words: &[whixpi_core::WordRecord], mode: whixpi_core::ContentMode, glossary: &[whixpi_core::GlossaryEntry]) -> Vec<whixpi_core::WordRecord>` *(delegates to `normalize_word_sequence`)*
  - `pub fn normalize_word_records_for_language(&self, words: &[whixpi_core::WordRecord], language: whixpi_core::LanguageCode, mode: whixpi_core::ContentMode, glossary: &[whixpi_core::GlossaryEntry]) -> Vec<whixpi_core::WordRecord>`
  - `pub fn process_words_for_language(&self, words: &mut [whixpi_core::WordRecord], language: whixpi_core::LanguageCode, mode: whixpi_core::ContentMode, glossary: &[whixpi_core::GlossaryEntry])`
  - `pub fn split_sentences_turkish(text: &str) -> Vec<String>` (protects `"3."`, `"1."`, `"Dr."`, abbreviations!)
  - `pub fn split_sentences_for_language(text: &str, language: whixpi_core::LanguageCode) -> Vec<String>`

## 8. `whixpi-timing` (`c4-nlp-timing`)
- `pub struct TimingPipelineConfig` (`From<whixpi_core::ModePreset>`, preserves `max_lines == 0` as unlimited/RAW; Phase 4 adds `pub fn from_preset_with_overrides(preset: &whixpi_core::ModePreset, overrides: &whixpi_core::TimingOverrides) -> Self`)
- `pub fn refine_chronos_2(words: &[whixpi_core::WordRecord], samples_16k: &[f32]) -> Vec<whixpi_core::WordRecord>` (2-band RMS + Spectral Flux boundary snap)
- `pub fn apply_word_bridge(words: &[whixpi_core::WordRecord], bridge_ms: u64) -> Vec<whixpi_core::WordRecord>`
- `pub fn segment_miller_2(words: &[whixpi_core::WordRecord], preset: &whixpi_core::ModePreset) -> Vec<whixpi_core::SentenceRecord>` (Netflix TR DP: 42 CPL, 2 lines, 17 CPS, 833-7000 ms, 84 ms gap, ordinal guard)
- `pub fn segment_miller_2_with_overrides(words: &[whixpi_core::WordRecord], preset: &whixpi_core::ModePreset, overrides: &whixpi_core::TimingOverrides) -> Vec<whixpi_core::SentenceRecord>` *(Phase 4; enforces `max_words`, `max_lines` including `0`=RAW / `1`=single-line, and explicit `base_limit`)*
- `pub fn apply_sentence_bridge(sentences: &[whixpi_core::SentenceRecord], bridge_ms: u64) -> Vec<whixpi_core::SentenceRecord>`
- `pub fn apply_sentence_bridge_with_min_gap(sentences: &[whixpi_core::SentenceRecord], bridge_ms: u64, min_gap_ms: u64) -> Vec<whixpi_core::SentenceRecord>`
- `pub fn build_isolated_branches(aligned_words: &[whixpi_core::WordRecord], samples_16k: &[f32], preset: &whixpi_core::ModePreset) -> TimingBranchesResult` (`dmm_words`, `word_srt_words`, `sentences`)
- `pub fn build_isolated_branches_with_overrides(aligned_words: &[whixpi_core::WordRecord], samples_16k: &[f32], preset: &whixpi_core::ModePreset, overrides: &whixpi_core::TimingOverrides) -> TimingBranchesResult` *(Phase 4)*

## 9. `whixpi-export` (`c5-export`)
- `pub fn export_all(doc: &whixpi_core::DmmDocument, formats: &[whixpi_core::OutputFormat], output_stem: &std::path::Path) -> whixpi_core::Result<Vec<std::path::PathBuf>>`
- `pub fn export_all_with_word_srt(doc: &whixpi_core::DmmDocument, word_srt_words: Option<&[whixpi_core::WordRecord]>, formats: &[whixpi_core::OutputFormat], output_stem: &std::path::Path) -> whixpi_core::Result<Vec<std::path::PathBuf>>`
- `pub fn export_single(doc: &whixpi_core::DmmDocument, format: whixpi_core::OutputFormat, output_stem: &std::path::Path) -> whixpi_core::Result<Vec<std::path::PathBuf>>`
- `pub fn write_dmm_package(doc: &whixpi_core::DmmDocument, output_stem: &std::path::Path) -> whixpi_core::Result<Vec<std::path::PathBuf>>` (UTF-8 NO BOM! `<stem>_veri.json`, `<stem>_veri_timing.json`, `<stem>_veri_words.csv`)

## 10. `whixpi-asr` (Phase 4 Additions)
- `pub enum GgmlBackendKind { WhisperCpp, TranscribeCpp }` (`program_label(self) -> &'static str`: `"whisper-cli"` / `"transcribe-cli"`)
- `pub struct AudioWindow { pub start_sample: usize, pub end_sample: usize }` (`len(&self) -> usize`, `is_empty(&self) -> bool`)
- `pub fn plan_parakeet_windows(total_samples: usize, chunk_start_sample: u64, speech_segments: Option<&[whixpi_core::SpeechSegment]>) -> Vec<AudioWindow>` (`<= 28 s` / `2.0 s` overlap for VAD segments; `30 s` window / `28 s` stride for raw audio)
- `pub fn stitch_parakeet_windows(window_results: &[(AudioWindow, Vec<whixpi_core::WordRecord>)], base_start_sec: f64, max_overlap_words: usize) -> Vec<whixpi_core::WordRecord>` (keeps disjoint VAD segments isolated; trims `0.15 s` edge-truncated boundary words across overlapping windows)
- `ParakeetOnnxEngine::transcribe_chunk_with_segments(&mut self, chunk: &whixpi_core::AudioChunk, language: whixpi_core::LanguageCode, mode: whixpi_core::ContentMode, speech_segments: Option<&[whixpi_core::SpeechSegment]>) -> whixpi_core::Result<whixpi_core::AsrChunkOutput>` (`AsrEngine::transcribe_chunk` delegates with `None`)
- `pub fn parse_transcribe_cpp_output(...)` & `pub fn parse_whisper_cli_json(...)` (re-exported from `whixpi_asr::subprocess_runner`)
- `GgmlSubprocessEngine`: hardened with `ChildJobObject`, `16 MiB` bounded pipe draining, `DEFAULT_SUBPROCESS_TIMEOUT_SECS = 1200`, atomic temp files (`create_new(true)` + `TempFileGuard`), no `--max-context 0` (`whisper.cpp#4098`), and Windows non-ASCII path handling (`whisper.cpp#4018`).

## 11. `whixpi-align` (Phase 4 Additions)
- `pub const MAX_VITERBI_CELLS: usize = 64_000_000;` (caps `num_frames * num_states` backpointer matrix at ~256 MiB as `u32`; checked via `checked_mul` before allocation, returning `WhixpiError::InvalidInput` on overflow/cap breach)
- `pub fn to_turkish_phonetic_proxy(...)` (re-exported; handles NFC/`I\u{0307}`, `u64` Turkish scales up to `kentilyon`, full ordinals `>10`, and mixed apostrophe/product forms like `"Claude'un"`, `"GPT-4o"`, `"%20'si"`, `"4K"` without altering display text)
