import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { openUrl } from '@tauri-apps/plugin-opener';
import type {
  AppConfig,
  AppStateDto,
  ContentMode,
  DmmDocument,
  EngineEvent,
  GlossaryImportDto,
  McpClientId,
  ModelDownloadProgressDto,
  ModelStatusDto,
  OutputFormat,
  PreviewAudioDto,
  RecentHistoryEntry,
  ReexportResponse,
  SecurityConfig,
  TimingOverrides,
  TimingStatus,
  UiLanguage,
  UpdateCheckDto,
  WordEdit,
  WordRecord
} from './types';
import { buildClientSnippet, buildSkillMarkdown } from './skills';

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

const DEFAULT_MOCK_CONFIG: AppConfig = {
  config_version: 1,
  ui_language: 'tr',
  ui_theme: 'dark',
  default_mode: 'video',
  default_model: null,
  default_formats: ['dmm_package', 'sentence_srt', 'word_srt', 'plain_txt'],
  output_dir_override: null,
  models_dir: null,
  log_level: 'normal',
  history_mode: 'session_ram_only',
  check_updates_on_start: false,
  enable_diarization: false,
  glossary: [
    { wrong: 'viks pi', correct: 'WHIXPI', case_sensitive: false, whole_word: true },
    { wrong: 'tor i', correct: 'Tauri', case_sensitive: false, whole_word: true }
  ],
  hf_endpoint_override: null
};

const DEFAULT_MOCK_SECURITY: SecurityConfig = {
  security_version: 1,
  mcp_enabled: false,
  mcp_allow_read: true,
  mcp_allow_transcribe: true,
  mcp_allow_config_glossary: false,
  mcp_allow_model_manage: false,
  mcp_allow_batch_queue: false,
  mcp_allow_update_check: false,
  mcp_allow_update_apply: false,
  allowed_roots: [],
  allow_unverified_local_models: false
};

let mockConfig: AppConfig = structuredClone(DEFAULT_MOCK_CONFIG);
let mockSecurity: SecurityConfig = structuredClone(DEFAULT_MOCK_SECURITY);
let mockRecentHistory: RecentHistoryEntry[] = [];
let mockWhisperCliFound = false;
let mockWhisperCliBackend: 'cuda' | 'cpu' | null = null;
let mockModels: ModelStatusDto[] = [
  {
    id: 'silero-vad-v6.2',
    display_name: 'Silero VAD v6.2',
    kind: 'vad',
    license_id: 'MIT',
    badge: 'green',
    installed: true,
    verified: true,
    total_bytes: 2_327_524,
    pinned: true
  },
  {
    id: 'qitv-asr-tr-parakeet',
    display_name: 'QiTV ASR TR Parakeet TDT 0.6B (INT8 ONNX)',
    kind: 'asr',
    license_id: 'CC-BY-4.0',
    badge: 'green',
    installed: true,
    verified: true,
    total_bytes: 678_279_354,
    pinned: true
  },
  {
    id: 'bitig-large-v1.0-q5_0',
    display_name: 'Bitig Large v1.0 (GGML q5_0)',
    kind: 'asr',
    license_id: 'Apache-2.0',
    badge: 'green',
    installed: false,
    verified: false,
    total_bytes: 1_081_140_203,
    pinned: true
  },
  {
    id: 'omniasr-ctc-300m-int8',
    display_name: 'OmniASR CTC 300M Forced Aligner (INT8 ONNX)',
    kind: 'aligner',
    license_id: 'Apache-2.0',
    badge: 'green',
    installed: false,
    verified: false,
    total_bytes: 366_832_416,
    pinned: true
  },
  {
    id: 'demucs-v4-mit',
    display_name: 'Demucs v4 htdemucs (MIT ONNX)',
    kind: 'vocal',
    license_id: 'MIT',
    badge: 'green',
    installed: false,
    verified: false,
    total_bytes: 0,
    pinned: false
  },
  {
    id: 'nizarcan-parakeet-tr-en-0.6b',
    display_name: 'Parakeet Unified TR-EN 0.6B (Q8_0 GGUF)',
    kind: 'asr',
    license_id: 'NVIDIA-Open-Model-2025-10-24',
    badge: 'yellow',
    installed: false,
    verified: false,
    total_bytes: 731_357_952,
    pinned: true
  }
];

const mockEventListeners = new Set<(event: EngineEvent) => void>();
const mockModelProgressListeners = new Set<(progress: ModelDownloadProgressDto) => void>();
const mockTimers = new Map<string, number>();

function emitMockModelProgress(progress: ModelDownloadProgressDto): void {
  for (const listener of mockModelProgressListeners) {
    listener(progress);
  }
}

function buildMockSilentWavBase64(durationSec = 12): string {
  const sampleRate = 8000;
  const numSamples = Math.max(1, Math.floor(sampleRate * durationSec));
  const dataSize = numSamples;
  const buffer = new ArrayBuffer(44 + dataSize);
  const view = new DataView(buffer);
  const writeAscii = (offset: number, text: string) => {
    for (let i = 0; i < text.length; i++) {
      view.setUint8(offset + i, text.charCodeAt(i));
    }
  };
  writeAscii(0, 'RIFF');
  view.setUint32(4, 36 + dataSize, true);
  writeAscii(8, 'WAVE');
  writeAscii(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate, true);
  view.setUint16(32, 1, true);
  view.setUint16(34, 8, true);
  writeAscii(36, 'data');
  view.setUint32(40, dataSize, true);
  const bytes = new Uint8Array(buffer);
  bytes.fill(128, 44);
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export function generateSampleDmmDocument(wordCount = 10_500): DmmDocument {
  const phraseBank = [
    'Bugün',
    'yerel',
    'Türkçe',
    'altyazı',
    've',
    'milisaniye',
    'kelime',
    'zamanlamasını',
    'sıfır',
    'telemetri',
    'ile',
    'nasıl',
    'ürettiğimizi',
    'inceliyoruz.',
    'Bu',
    '3.',
    'bölümde',
    'Rust,',
    'Tauri',
    'v2',
    've',
    'ONNX',
    'Runtime',
    'mimarisi',
    'bir',
    'araya',
    'geliyor.',
    'Model',
    'ağırlıkları',
    'tamamen',
    'SHA-256',
    'doğrulamasıyla',
    'indiriliyor',
    've',
    'internetsiz',
    'çalışıyor.',
    'Cümle',
    'bölümleme',
    'sırasında',
    'sıra',
    'sayıları',
    'korunur.'
  ];

  const words: WordRecord[] = [];
  let cursor = 0.2;
  for (let i = 0; i < wordCount; i++) {
    const baseWord = phraseBank[i % phraseBank.length];
    const dur = 0.19 + ((i * 37) % 18) * 0.015;
    let start: number | null = Number(cursor.toFixed(3));
    let end: number | null = Number((cursor + dur).toFixed(3));
    let score: number | null = Number((0.78 + ((i * 19) % 21) * 0.01).toFixed(3));
    let timing_status: TimingStatus = 'timed';

    if (i % 97 === 14) {
      score = Number((0.46 + (i % 19) * 0.01).toFixed(3));
    }
    if (i > 0 && i % 410 === 0) {
      start = null;
      score = 0.42;
      timing_status = 'missing_start';
    } else if (i > 0 && i % 730 === 0) {
      const tmp = start;
      start = end;
      end = tmp;
      score = 0.35;
      timing_status = 'invalid_timing';
    }

    words.push({
      id: i + 1,
      word: baseWord,
      start,
      end,
      alignment_score: score,
      timing_status
    });
    cursor += dur + (i % 14 === 13 ? 0.34 : 0.06);
  }

  const timedWords = words.filter((w) => w.timing_status === 'timed').length;
  const untimedWords = words.filter(
    (w) =>
      w.timing_status === 'missing_start' ||
      w.timing_status === 'missing_end' ||
      w.timing_status === 'missing_both'
  ).length;
  const invalidWords = words.filter((w) => w.timing_status === 'invalid_timing').length;

  return {
    schema_version: '1.0',
    source: {
      file_name: 'ornek_uzun_video.mp4',
      language: 'tr',
      duration_seconds: Number(cursor.toFixed(3))
    },
    status: invalidWords > 0 ? 'success_with_warnings' : 'success',
    warnings:
      invalidWords > 0
        ? [
            {
              code: 'TIMING_REVIEW',
              message: 'Sample contains synthetic low-confidence and invalid-timing entries for QA.',
              stage: 'align'
            }
          ]
        : [],
    stages: {
      decode: { status: 'ok', duration_ms: 420 },
      vad: { status: 'ok', duration_ms: 190 },
      asr: { status: 'ok', duration_ms: 6820 },
      align: { status: 'ok', duration_ms: 2140 }
    },
    processing: {
      language: 'tr',
      model_name: 'qitv-asr-tr-parakeet-int8',
      content_mode: 'video',
      bridge_ms: 100,
      word_bridge_ms: 50,
      max_lines: '2',
      max_words: '0',
      base_limit: 75,
      alignment_engine: 'OmniASR-300m',
      device: 'cpu',
      cuda_available: false,
      ffmpeg_source: 'symphonia_native',
      ffmpeg_executable: 'symphonia_native',
      compute_type: 'int8'
    },
    sentences: [
      {
        id: 1,
        text: 'Bugün yerel Türkçe altyazı ve milisaniye kelime zamanlamasını sıfır telemetri ile nasıl ürettiğimizi inceliyoruz.',
        start: 0.2,
        end: 4.85
      }
    ],
    words,
    validation: {
      total_words: words.length,
      timed_words: timedWords,
      untimed_words: untimedWords,
      invalid_timing_words: invalidWords,
      warning_count: invalidWords > 0 ? 1 : 0
    }
  };
}

export async function getAppState(): Promise<AppStateDto> {
  if (!isTauriRuntime()) {
    return {
      app_version: '1.0.0',
      config: structuredClone(mockConfig),
      security: structuredClone(mockSecurity),
      hardware: {
        os_version: 'Windows 11 (Preview)',
        cpu_cores: 16,
        total_ram_mb: 32768,
        gpu_name: 'NVIDIA GeForce RTX 4060 Ti',
        free_vram_mb: 14120,
        total_vram_mb: 16380,
        is_portable_mode: false
      },
      portable_mode: false,
      zero_port_ipc: true,
      engine_available: true,
      models_dir: 'C:\\Users\\Preview\\AppData\\Local\\whixpi\\WHIXPI\\data\\models',
      whisper_cli_found: mockWhisperCliFound,
      whisper_cli_backend: mockWhisperCliBackend,
      transcribe_cli_found: false
    };
  }
  return invoke<AppStateDto>('get_app_state');
}

export async function saveAppConfig(config: AppConfig): Promise<AppConfig> {
  if (!isTauriRuntime()) {
    mockConfig = JSON.parse(JSON.stringify(config));
    if (mockConfig.history_mode !== 'local_recent20') {
      mockRecentHistory = [];
    }
    return JSON.parse(JSON.stringify(mockConfig));
  }
  return invoke<AppConfig>('save_app_config', { config });
}

export async function resetAppConfig(): Promise<AppConfig> {
  if (!isTauriRuntime()) {
    mockConfig = structuredClone(DEFAULT_MOCK_CONFIG);
    mockRecentHistory = [];
    return structuredClone(mockConfig);
  }
  return invoke<AppConfig>('reset_app_config');
}

export async function loadRecentHistory(): Promise<RecentHistoryEntry[]> {
  if (!isTauriRuntime()) {
    if (mockConfig.history_mode !== 'local_recent20') {
      mockRecentHistory = [];
      return [];
    }
    return structuredClone(mockRecentHistory);
  }
  return invoke<RecentHistoryEntry[]>('load_recent_history');
}

export async function recordRecentHistory(
  entry: RecentHistoryEntry
): Promise<RecentHistoryEntry[]> {
  if (!isTauriRuntime()) {
    if (mockConfig.history_mode !== 'local_recent20') {
      mockRecentHistory = [];
      return [];
    }
    const baseName = entry.file_name.split(/[\\/]/).pop() ?? entry.file_name;
    const clean: RecentHistoryEntry = {
      id: entry.id,
      file_name: baseName,
      mode: entry.mode,
      status: entry.status,
      duration_seconds:
        Number.isFinite(entry.duration_seconds) && entry.duration_seconds >= 0
          ? Number(entry.duration_seconds.toFixed(3))
          : 0,
      word_count: entry.word_count,
      created_at_utc: entry.created_at_utc || new Date().toISOString(),
      output_dir: entry.output_dir
    };
    mockRecentHistory = [clean, ...mockRecentHistory.filter((x) => x.id !== clean.id)].slice(0, 20);
    return structuredClone(mockRecentHistory);
  }
  return invoke<RecentHistoryEntry[]>('record_recent_history', { entry });
}

export async function clearRecentHistory(): Promise<void> {
  if (!isTauriRuntime()) {
    mockRecentHistory = [];
    return;
  }
  return invoke<void>('clear_recent_history');
}

export async function saveSecurityConfig(security: SecurityConfig): Promise<SecurityConfig> {
  if (!isTauriRuntime()) {
    mockSecurity = JSON.parse(JSON.stringify(security));
    return JSON.parse(JSON.stringify(mockSecurity));
  }
  return invoke<SecurityConfig>('save_security_config', { security });
}

export async function listModels(): Promise<ModelStatusDto[]> {
  if (!isTauriRuntime()) {
    return structuredClone(mockModels);
  }
  return invoke<ModelStatusDto[]>('list_models');
}

export async function verifyModel(modelId: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    const found = mockModels.find((m) => m.id === modelId);
    if (found && found.installed) {
      found.verified = true;
      return true;
    }
    return false;
  }
  return invoke<boolean>('verify_model', { modelId });
}

export async function downloadModel(
  modelId: string,
  acceptLicenseId?: string | null
): Promise<string> {
  if (!isTauriRuntime()) {
    const found = mockModels.find((m) => m.id === modelId);
    if (!found || found.pinned === false || found.total_bytes === 0) {
      throw 'Model is not pinned yet (fail-closed)';
    }
    const steps: Array<{ pct: number; stage: string; delay: number }> = [
      { pct: 18, stage: 'downloading', delay: 160 },
      { pct: 49, stage: 'downloading', delay: 180 },
      { pct: 81, stage: 'downloading', delay: 180 },
      { pct: 100, stage: 'verifying_sha256', delay: 180 },
      { pct: 100, stage: 'installing', delay: 140 },
      { pct: 100, stage: 'completed', delay: 90 }
    ];
    for (const s of steps) {
      emitMockModelProgress({
        model_id: modelId,
        file_name: `${modelId}.bin`,
        file_index: 1,
        file_count: 1,
        downloaded_bytes: Math.round((found.total_bytes * s.pct) / 100),
        total_bytes: found.total_bytes,
        percent: s.pct,
        stage: s.stage
      });
      await new Promise((r) => setTimeout(r, s.delay));
    }
    found.installed = true;
    found.verified = true;
    return `models/${modelId}`;
  }
  return invoke<string>('download_model', {
    modelId,
    acceptLicenseId: acceptLicenseId ?? null
  });
}

export async function removeModel(modelId: string): Promise<void> {
  if (!isTauriRuntime()) {
    const found = mockModels.find((m) => m.id === modelId);
    if (found) {
      found.installed = false;
      found.verified = false;
    }
    return;
  }
  return invoke<void>('remove_model', { modelId });
}

export async function subscribeModelDownloadProgress(
  cb: (p: ModelDownloadProgressDto) => void
): Promise<() => void> {
  if (!isTauriRuntime()) {
    mockModelProgressListeners.add(cb);
    return () => {
      mockModelProgressListeners.delete(cb);
    };
  }
  return listen<ModelDownloadProgressDto>('whixpi://model-download-progress', (event) => {
    cb(event.payload);
  });
}

export async function readPreviewAudio(path: string): Promise<PreviewAudioDto> {
  if (!isTauriRuntime()) {
    const base64_data = buildMockSilentWavBase64(12);
    const byte_len = Math.floor((base64_data.length * 3) / 4);
    return {
      mime: 'audio/wav',
      base64_data,
      byte_len,
      file_name: extractFileName(path) || 'preview_mock.wav'
    };
  }
  return invoke<PreviewAudioDto>('read_preview_audio', { path });
}

export async function getCanonicalSkillMarkdown(): Promise<string> {
  if (!isTauriRuntime()) {
    return buildSkillMarkdown();
  }
  return invoke<string>('get_canonical_skill_markdown');
}

export async function getDiagnosticBundle(): Promise<string> {
  if (!isTauriRuntime()) {
    return [
      'WHIXPI Diagnostic Bundle (Preview)',
      'version=1.0.0',
      'os=Windows 11, cpu_cores=16, ram_mb=32768',
      'gpu=NVIDIA GeForce RTX 4060 Ti, vram_mb=14120/16380',
      'models=qitv-asr-tr-parakeet(installed=true,verified=true), silero-vad-v6.2(installed=true,verified=true)',
      'log: level=info module=whixpi_desktop event_code=app_started portable=false',
      'log: level=info module=whixpi_audio event_code=decode_ok codec=aac file_ext=.mp4 has_non_ascii_path=true',
      'log: level=info module=whixpi_log event_code=redaction_active path=<PATH:ext=.mp4,non_ascii=true> user=<USER>'
    ].join('\n');
  }
  return invoke<string>('get_diagnostic_bundle');
}

export async function purgeLogs(): Promise<number> {
  if (!isTauriRuntime()) return 3;
  return invoke<number>('purge_logs');
}

export async function exportReeditDocument(
  document: DmmDocument,
  edits: WordEdit[],
  formats: OutputFormat[],
  outputDir: string,
  stem: string
): Promise<ReexportResponse> {
  if (!isTauriRuntime()) {
    const updated: DmmDocument = JSON.parse(JSON.stringify(document));
    for (const edit of edits) {
      const target = updated.words[edit.word_id - 1];
      if (target) {
        target.word = edit.new_word;
        if (edit.new_start !== undefined && edit.new_start !== null) {
          target.start = edit.new_start;
        }
        if (edit.new_end !== undefined && edit.new_end !== null) {
          target.end = edit.new_end;
        }
      }
    }
    return {
      written_files: formats.map((f) => `${stem}_${f}`),
      applied_edits: edits.length,
      document: updated
    };
  }
  return invoke<ReexportResponse>('export_reedit_document', {
    request: {
      document,
      edits,
      formats,
      output_dir: outputDir,
      stem
    }
  });
}

export async function loadDmmDocument(path: string): Promise<DmmDocument> {
  if (!isTauriRuntime()) {
    return generateSampleDmmDocument(10_500);
  }
  return invoke<DmmDocument>('load_dmm_document', { path });
}

export async function getMcpClientSnippet(client: McpClientId): Promise<string> {
  if (!isTauriRuntime()) {
    return buildClientSnippet(client, 'C:\\Program Files\\WHIXPI\\whixpi.exe');
  }
  return invoke<string>('get_mcp_client_snippet', { client });
}

export interface StartTranscriptionOptions {
  language?: string | null;
  modelId?: string | null;
  timingOverrides?: TimingOverrides | null;
}

function normalizeTimingOverrides(raw?: TimingOverrides | null): TimingOverrides | null {
  if (!raw) return null;
  const out: TimingOverrides = {};
  if (typeof raw.bridge_ms === 'number' && Number.isFinite(raw.bridge_ms)) {
    out.bridge_ms = raw.bridge_ms;
  }
  if (typeof raw.word_bridge_ms === 'number' && Number.isFinite(raw.word_bridge_ms)) {
    out.word_bridge_ms = raw.word_bridge_ms;
  }
  if (typeof raw.base_limit === 'number' && Number.isFinite(raw.base_limit)) {
    out.base_limit = raw.base_limit;
  }
  if (typeof raw.max_lines === 'number' && Number.isFinite(raw.max_lines)) {
    out.max_lines = raw.max_lines;
  }
  if (typeof raw.max_words === 'number' && Number.isFinite(raw.max_words)) {
    out.max_words = raw.max_words;
  }
  return Object.keys(out).length > 0 ? out : null;
}

export async function startTranscription(
  inputPath: string,
  outputDir: string | null,
  mode: ContentMode,
  formats: OutputFormat[],
  options?: StartTranscriptionOptions
): Promise<string> {
  if (!isTauriRuntime()) {
    const jobId = `mock-${crypto.randomUUID().slice(0, 8)}`;
    const emit = (ev: EngineEvent) => {
      for (const listener of mockEventListeners) {
        listener(ev);
      }
    };
    const steps: Array<{ delay: number; stage: string; pct: number; msg: string }> = [
      { delay: 120, stage: 'decode', pct: 12, msg: '16 kHz mono' },
      { delay: 420, stage: 'vad', pct: 30, msg: 'Silero VAD' },
      { delay: 620, stage: 'asr_align', pct: 58, msg: 'Parakeet + OmniASR' },
      { delay: 500, stage: 'timing', pct: 80, msg: 'Chronos 2.0 + Miller 2.0' },
      { delay: 400, stage: 'export', pct: 94, msg: 'DMM + SRT' }
    ];
    window.setTimeout(() => emit({ type: 'started', job_id: jobId, mode }), 40);
    let idx = 0;
    const runNext = () => {
      if (idx < steps.length) {
        const s = steps[idx++];
        const id = window.setTimeout(() => {
          emit({ type: 'progress', job_id: jobId, stage: s.stage, percent: s.pct, message: s.msg });
          runNext();
        }, s.delay);
        mockTimers.set(jobId, id);
      } else {
        const id = window.setTimeout(() => {
          mockTimers.delete(jobId);
          emit({
            type: 'completed',
            job_id: jobId,
            output_files: formats.map((f) =>
              f === 'dmm_package' ? `${inputPath}_veri_timing.json` : `${inputPath}.${f}`
            ),
            word_count: 10_500,
            sentence_count: 420,
            duration_ms: 2180
          });
        }, 380);
        mockTimers.set(jobId, id);
      }
    };
    runNext();
    return jobId;
  }
  const res = await invoke<{ job_id: string }>('start_transcription', {
    request: {
      input_path: inputPath,
      output_dir: outputDir,
      mode,
      formats,
      language: options?.language?.trim() || null,
      model_id: options?.modelId?.trim() || null,
      timing_overrides: normalizeTimingOverrides(options?.timingOverrides)
    }
  });
  return res.job_id;
}

export async function cancelTranscription(jobId: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    const timer = mockTimers.get(jobId);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      mockTimers.delete(jobId);
    }
    window.setTimeout(() => {
      for (const listener of mockEventListeners) {
        listener({ type: 'cancelled', job_id: jobId });
      }
    }, 180);
    return true;
  }
  return invoke<boolean>('cancel_transcription', { jobId });
}

export async function checkForUpdates(): Promise<UpdateCheckDto> {
  if (!isTauriRuntime()) {
    return {
      current_version: '1.0.0',
      latest_version: null,
      signed_updates_enabled: true,
      release_url: 'https://github.com/orcnt/WHIXPI/releases',
      note_code: 'manual_check_offline_channel',
      pubkey_pinned: false,
      allow_downgrades: false
    };
  }
  return invoke<UpdateCheckDto>('check_for_updates');
}

export async function subscribeEngineEvents(
  handler: (event: EngineEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    mockEventListeners.add(handler);
    return () => {
      mockEventListeners.delete(handler);
    };
  }
  return listen<EngineEvent>('whixpi://engine-event', (event) => {
    handler(event.payload);
  });
}

export async function pickMediaFiles(): Promise<string[]> {
  if (!isTauriRuntime()) {
    return ['D:\\Videolar\\ornek_bolum_03.mp4', 'D:\\Videolar\\ornek_bolum_04.mp4'];
  }
  return invoke<string[]>('pick_media_files');
}

export async function pickMediaFile(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return 'D:\\Videolar\\ornek_bolum_03.mp4';
  }
  return invoke<string | null>('pick_media_file');
}

export async function pickOutputDir(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return 'D:\\Videolar\\WHIXPI_Cikti';
  }
  return invoke<string | null>('pick_output_dir');
}

export async function pickGlossaryFile(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return 'D:\\Videolar\\sozluk.txt';
  }
  return invoke<string | null>('pick_glossary_file');
}

export async function importGlossaryFile(path: string): Promise<GlossaryImportDto> {
  if (!isTauriRuntime()) {
    const nextCfg: AppConfig = JSON.parse(JSON.stringify(mockConfig));
    nextCfg.glossary = [
      ...nextCfg.glossary,
      { wrong: 'antropik', correct: 'Anthropic', case_sensitive: false, whole_word: true }
    ];
    mockConfig = nextCfg;
    return {
      file_name: extractFileName(path),
      imported_count: 1,
      total_count: nextCfg.glossary.length,
      config: JSON.parse(JSON.stringify(nextCfg))
    };
  }
  return invoke<GlossaryImportDto>('import_glossary_file', { path });
}

export async function openOutputFolder(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  return invoke<void>('open_output_folder', { path });
}

export async function openModelsFolder(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  return invoke<void>('open_models_folder');
}

export async function installWhisperRuntime(
  variant: 'cuda' | 'cpu' | 'auto' = 'auto'
): Promise<string> {
  if (!isTauriRuntime()) {
    const resolved: 'cuda' | 'cpu' = variant === 'cpu' ? 'cpu' : 'cuda';
    const total = resolved === 'cuda' ? 735_571_214 : 9_168_428;
    const fname =
      resolved === 'cuda' ? 'whisper-bin-win-cuda-12.4.0-x64.zip' : 'whisper-bin-x64.zip';
    const steps: Array<{ pct: number; stage: string; delay: number }> = [
      { pct: 25, stage: 'downloading', delay: 140 },
      { pct: 68, stage: 'downloading', delay: 160 },
      { pct: 100, stage: 'verifying_sha256', delay: 160 },
      { pct: 100, stage: 'installing', delay: 140 },
      { pct: 100, stage: 'completed', delay: 80 }
    ];
    for (const s of steps) {
      emitMockModelProgress({
        model_id: 'whisper-cpp-runtime',
        file_name: fname,
        file_index: 1,
        file_count: 1,
        downloaded_bytes: Math.round((total * s.pct) / 100),
        total_bytes: total,
        percent: s.pct,
        stage: s.stage
      });
      await new Promise((r) => setTimeout(r, s.delay));
    }
    mockWhisperCliFound = true;
    mockWhisperCliBackend = resolved;
    return 'C:\\WHIXPI\\bin\\whisper-cli.exe';
  }
  return invoke<string>('install_whisper_runtime', { variant });
}

export async function removeWhisperRuntime(): Promise<void> {
  if (!isTauriRuntime()) {
    mockWhisperCliFound = false;
    mockWhisperCliBackend = null;
    return;
  }
  return invoke<void>('remove_whisper_runtime');
}

export function parentDirOfPath(filePath: string): string {
  const slashIdx = Math.max(filePath.lastIndexOf('\\'), filePath.lastIndexOf('/'));
  if (slashIdx > 0) {
    return slashIdx === 2 && filePath[1] === ':'
      ? filePath.slice(0, 3)
      : filePath.slice(0, slashIdx);
  }
  if (slashIdx === 0) {
    return filePath.slice(0, 1);
  }
  return '';
}

export async function pickDirectory(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return 'D:\\Videolar\\WHIXPI_Cikti';
  }
  const selected = await openDialog({ directory: true, multiple: false });
  if (!selected || Array.isArray(selected)) return null;
  return selected;
}

export async function pickDmmJsonFile(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return 'ornek_veri_timing.json';
  }
  const selected = await openDialog({
    multiple: false,
    filters: [{ name: 'DMM JSON', extensions: ['json'] }]
  });
  if (!selected || Array.isArray(selected)) return null;
  return selected;
}

export async function openSafeExternalUrl(url: string): Promise<void> {
  if (!/^https:\/\/(github\.com\/orcnt\/WHIXPI\/|huggingface\.co\/|www\.nvidia\.com\/en-us\/agreements\/)/i.test(url)) {
    return;
  }
  if (!isTauriRuntime()) {
    window.open(url, '_blank', 'noopener,noreferrer');
    return;
  }
  await openUrl(url);
}

export function triggerTextDownload(filename: string, content: string): void {
  const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

export function extractFileName(filePath: string): string {
  const normalized = filePath.replace(/\\/g, '/');
  const idx = normalized.lastIndexOf('/');
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatTimecode(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds)) return '—';
  const totalMs = Math.max(0, Math.round(seconds * 1000));
  const hrs = Math.floor(totalMs / 3_600_000);
  const mins = Math.floor((totalMs % 3_600_000) / 60_000);
  const secs = Math.floor((totalMs % 60_000) / 1000);
  const ms = totalMs % 1000;
  const pad2 = (n: number) => String(n).padStart(2, '0');
  const pad3 = (n: number) => String(n).padStart(3, '0');
  return hrs > 0
    ? `${pad2(hrs)}:${pad2(mins)}:${pad2(secs)}.${pad3(ms)}`
    : `${pad2(mins)}:${pad2(secs)}.${pad3(ms)}`;
}

export function localizeUpdateNote(lang: UiLanguage, noteCode: string): string {
  if (noteCode === 'manual_check_offline_channel') {
    return lang === 'tr'
      ? 'Çevrimdışı kanal hazır; yeni sürüm bilgisi yalnız GitHub Releases üzerinden manuel kontrol edilir.'
      : 'Offline channel ready; release metadata is checked manually via GitHub Releases only.';
  }
  return noteCode;
}
