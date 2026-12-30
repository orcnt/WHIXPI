export type UiLanguage = 'tr' | 'en';
export type UiTheme = 'dark' | 'light' | 'system';
export type ContentMode = 'video' | 'film' | 'music' | 'podcast';
export type TranscriptionLanguage = 'tr' | 'en' | 'auto';
export type LogLevel = 'off' | 'error_only' | 'normal' | 'verbose';
export type HistoryMode = 'session_ram_only' | 'local_recent20';

export interface TimingOverrides {
  bridge_ms?: number | null;
  word_bridge_ms?: number | null;
  base_limit?: number | null;
  max_lines?: number | null;
  max_words?: number | null;
}

export type OutputFormat =
  | 'dmm_package'
  | 'sentence_srt'
  | 'word_srt'
  | 'plain_txt'
  | 'timed_txt'
  | 'vtt'
  | 'ass_karaoke'
  | 'lrc'
  | 'markdown'
  | 'docx'
  | 'odt';

export type NavTab = 'transcribe' | 'preview' | 'models' | 'mcp' | 'settings';

export type McpClientId =
  | 'antigravity'
  | 'claude-desktop'
  | 'claude-code'
  | 'cursor'
  | 'codex'
  | 'vscode'
  | 'gemini-cli'
  | 'generic';

export interface GlossaryEntry {
  wrong: string;
  correct: string;
  case_sensitive: boolean;
  whole_word: boolean;
}

export interface AppConfig {
  config_version: number;
  ui_language: UiLanguage;
  ui_theme: UiTheme;
  default_mode: ContentMode;
  default_model?: string | null;
  default_formats: OutputFormat[];
  output_dir_override: string | null;
  models_dir: string | null;
  log_level: LogLevel;
  history_mode: HistoryMode;
  check_updates_on_start: boolean;
  enable_diarization: boolean;
  glossary: GlossaryEntry[];
  hf_endpoint_override: string | null;
}

export interface SecurityConfig {
  security_version: number;
  mcp_enabled: boolean;
  mcp_allow_read: boolean;
  mcp_allow_transcribe: boolean;
  mcp_allow_config_glossary: boolean;
  mcp_allow_model_manage: boolean;
  mcp_allow_batch_queue: boolean;
  mcp_allow_update_check: boolean;
  mcp_allow_update_apply: boolean;
  allowed_roots: string[];
  allow_unverified_local_models: boolean;
}

export interface HardwareDto {
  os_version: string;
  cpu_cores: number;
  total_ram_mb: number;
  gpu_name: string | null;
  free_vram_mb: number;
  total_vram_mb: number;
  is_portable_mode: boolean;
}

export interface AppStateDto {
  app_version: string;
  config: AppConfig;
  security: SecurityConfig;
  hardware: HardwareDto;
  portable_mode: boolean;
  zero_port_ipc: boolean;
  engine_available: boolean;
  models_dir?: string;
  whisper_cli_found?: boolean;
  whisper_cli_backend?: 'cuda' | 'cpu' | null;
  transcribe_cli_found?: boolean;
}

export interface ModelStatusDto {
  id: string;
  display_name: string;
  kind: string;
  license_id: string;
  badge: 'green' | 'yellow';
  installed: boolean;
  verified: boolean;
  total_bytes: number;
  pinned?: boolean;
}

export interface ModelDownloadProgressDto {
  model_id: string;
  file_name: string;
  file_index: number;
  file_count: number;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
  stage: string;
}

export interface PreviewAudioDto {
  mime: string;
  base64_data: string;
  byte_len: number;
  file_name: string;
  truncated?: boolean;
  duration_secs?: number | null;
}

export type TimingStatus =
  | 'timed'
  | 'missing_start'
  | 'missing_end'
  | 'missing_both'
  | 'invalid_timing';

export interface WordRecord {
  id: number;
  word: string;
  start: number | null;
  end: number | null;
  alignment_score: number | null;
  timing_status: TimingStatus;
}

export interface SentenceRecord {
  id: number;
  text: string;
  start: number | null;
  end: number | null;
  speaker?: string | null;
}

export interface WarningRecord {
  code: string;
  message: string;
  stage?: string | null;
}

export interface StageRecord {
  status: string;
  code?: string | null;
  message?: string | null;
  duration_ms?: number | null;
}

export interface ProcessingMetadata {
  language: string;
  model_name: string;
  content_mode: string;
  vram_profile?: string | null;
  bridge_ms: number;
  word_bridge_ms: number;
  max_lines: string;
  max_words: string;
  base_limit: number;
  alignment_engine: string;
  device: string;
  cuda_available: boolean;
  ffmpeg_source: string;
  ffmpeg_executable: string;
  gpu_name?: string | null;
  compute_type?: string | null;
}

export interface ValidationSummary {
  total_words: number;
  timed_words: number;
  untimed_words: number;
  invalid_timing_words: number;
  warning_count: number;
}

export interface DmmDocument {
  schema_version: string;
  source: {
    file_name: string;
    language: string;
    duration_seconds?: number | null;
  };
  status: string;
  warnings: WarningRecord[];
  stages: Record<string, StageRecord>;
  processing: ProcessingMetadata;
  sentences: SentenceRecord[];
  words: WordRecord[];
  validation: ValidationSummary;
}

export interface WordEdit {
  word_id: number;
  new_word: string;
  new_start?: number | null;
  new_end?: number | null;
}

export interface ReexportResponse {
  written_files: string[];
  applied_edits: number;
  document: DmmDocument;
}

export type EngineEvent =
  | { type: 'pong'; version: string }
  | { type: 'started'; job_id: string; mode: ContentMode }
  | { type: 'progress'; job_id: string; stage: string; percent: number; message: string }
  | { type: 'warning'; job_id: string; code: string; message: string }
  | {
      type: 'completed';
      job_id: string;
      output_files: string[];
      word_count: number;
      sentence_count: number;
      duration_ms: number;
    }
  | { type: 'failed'; job_id: string; exit_code: number; error: string }
  | { type: 'cancelled'; job_id: string };

export interface QueueItem {
  id: string;
  fileName: string;
  inputPath: string;
  outputDir: string | null;
  mode: ContentMode;
  formats: OutputFormat[];
  language?: TranscriptionLanguage;
  modelId?: string | null;
  timingOverrides?: TimingOverrides | null;
  status: 'queued' | 'starting' | 'running' | 'completed' | 'failed' | 'cancelled';
  cancelling?: boolean;
  percent: number;
  stageCode: string;
  stage: string;
  stageMessage?: string;
  warnings: Array<{ code: string; message: string }>;
  outputFiles: string[];
  wordCount: number;
  sentenceCount: number;
  durationMs: number;
  errorMessage?: string;
}

export interface GlossaryImportDto {
  file_name: string;
  imported_count: number;
  total_count: number;
  config: AppConfig;
}

export interface UpdateCheckDto {
  current_version: string;
  latest_version: string | null;
  signed_updates_enabled: boolean;
  release_url: string;
  note_code: string;
  pubkey_pinned?: boolean;
  allow_downgrades?: boolean;
}

export interface ToastItem {
  id: number;
  tone: 'ok' | 'warn' | 'error' | 'info';
  message: string;
}

export interface RecentHistoryEntry {
  id: string;
  file_name: string;
  mode: ContentMode;
  status: 'completed' | 'failed' | 'cancelled';
  duration_seconds: number;
  word_count: number;
  created_at_utc: string;
  output_dir: string | null;
}
