<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { i18n } from './lib/i18n/index.svelte';
  import { modelDownloads } from './lib/modelDownloads.svelte';
  import { tooltip } from './lib/tooltip';
  import {
    cancelTranscription,
    clearRecentHistory,
    extractFileName,
    getAppState,
    importGlossaryFile,
    isTauriRuntime,
    listModels,
    loadDmmDocument,
    loadRecentHistory,
    openOutputFolder,
    parentDirOfPath,
    pickGlossaryFile,
    recordRecentHistory,
    resetAppConfig,
    saveAppConfig,
    saveSecurityConfig,
    startTranscription,
    subscribeEngineEvents
  } from './lib/api';
  import type {
    AppConfig,
    AppStateDto,
    ContentMode,
    DmmDocument,
    EngineEvent,
    ModelStatusDto,
    NavTab,
    OutputFormat,
    QueueItem,
    RecentHistoryEntry,
    SecurityConfig,
    TimingOverrides,
    ToastItem,
    TranscriptionLanguage,
    UiLanguage,
    UiTheme
  } from './lib/types';
  import Icon from './lib/components/Icon.svelte';
  import ToastHost from './lib/components/ToastHost.svelte';
  import TooltipHost from './lib/components/TooltipHost.svelte';
  import TranscribeView from './lib/components/TranscribeView.svelte';
  import PreviewView from './lib/components/PreviewView.svelte';
  import ModelsView from './lib/components/ModelsView.svelte';
  import McpBridgeView from './lib/components/McpBridgeView.svelte';
  import SettingsPrivacyView from './lib/components/SettingsPrivacyView.svelte';

  let activeTab = $state<NavTab>('transcribe');
  let mainScrollEl = $state<HTMLElement | null>(null);
  let appState = $state<AppStateDto | null>(null);
  let models = $state<ModelStatusDto[]>([]);
  let modelsLoaded = $state(false);
  let modelsLoadFailed = $state(false);
  let queue = $state<QueueItem[]>([]);
  let recentHistory = $state<RecentHistoryEntry[]>([]);
  let batchRunning = $state(false);
  let batchStopRequested = false;
  const cancelledStartingIds = new Set<string>();
  let activeDocument = $state<DmmDocument | null>(null);
  let activeOutputDir = $state<string>('');
  let activeStem = $state<string>('');
  let activePreviewSourcePath = $state<string | null>(null);
  let previewPendingEdits = $state<Record<number, string>>({});
  let pendingPreviewReplacement = $state<{
    document: DmmDocument;
    outputDir: string;
    stem: string;
    sourcePath: string | null;
    notifyLoaded?: boolean;
  } | null>(null);
  let toasts = $state<ToastItem[]>([]);
  let nextToastId = 1;
  let isDragOverWindow = $state(false);
  let browserPreviewMode = $state(false);
  let resolvedTheme = $state<'dark' | 'light'>('dark');

  let selectedMode = $state<ContentMode>('video');
  let selectedLanguage = $state<TranscriptionLanguage>('tr');
  let selectedModel = $state<string>('');
  let selectedFormats = $state<OutputFormat[]>([
    'dmm_package',
    'sentence_srt',
    'word_srt',
    'plain_txt'
  ]);
  let timingOverrides = $state<TimingOverrides | null>(null);

  const navItems: Array<{ id: NavTab; icon: 'audio' | 'captions' | 'layers' | 'bridge' | 'shield' }> = [
    { id: 'transcribe', icon: 'audio' },
    { id: 'preview', icon: 'captions' },
    { id: 'models', icon: 'layers' },
    { id: 'mcp', icon: 'bridge' },
    { id: 'settings', icon: 'shield' }
  ];

  function extractErrorMessage(err: unknown): string {
    const raw =
      typeof err === 'string'
        ? err
        : err instanceof Error
          ? err.message
          : '';
    const trimmed = raw.trim();
    const lower = trimmed.toLocaleLowerCase('en-US');

    if (lower.includes('engine binary not found')) {
      return i18n.t.errors.engineNotFound;
    }
    if (lower.includes('insufficient free vram')) {
      return i18n.t.errors.insufficientVram;
    }
    if (lower.includes('audio_preview_too_large')) {
      return i18n.t.errors.audioTooLarge;
    }
    if (lower.includes('audio_path_rejected')) {
      return i18n.t.errors.audioPathRejected;
    }
    if (lower.includes('permission denied')) {
      return i18n.t.errors.permissionDenied;
    }
    const exitMatch = trimmed.match(/exited with code\s*(-?\d+)/i);
    if (exitMatch) {
      return `${i18n.t.errors.engineExited}: ${exitMatch[1]}`;
    }
    if (lower.includes('exited with code')) {
      return i18n.t.errors.engineExited;
    }
    if (lower.includes('not found')) {
      return i18n.t.errors.notFound;
    }
    return trimmed || i18n.t.errors.generic;
  }

  function pushToast(message: string, tone: ToastItem['tone'] = 'info') {
    const id = nextToastId++;
    toasts = [...toasts, { id, tone, message }];
    window.setTimeout(() => {
      toasts = toasts.filter((t) => t.id !== id);
    }, 4200);
  }

  function dismissToast(id: number) {
    toasts = toasts.filter((t) => t.id !== id);
  }

  function applyTheme(theme: UiTheme) {
    const resolved: 'dark' | 'light' =
      theme === 'system'
        ? window.matchMedia('(prefers-color-scheme: light)').matches
          ? 'light'
          : 'dark'
        : theme;
    resolvedTheme = resolved;
    document.documentElement.setAttribute('data-theme', resolved);
  }

  function navLabel(id: NavTab): string {
    switch (id) {
      case 'transcribe':
        return i18n.t.nav.transcribe;
      case 'preview':
        return i18n.t.nav.preview;
      case 'models':
        return i18n.t.nav.models;
      case 'mcp':
        return i18n.t.nav.mcp;
      case 'settings':
        return i18n.t.nav.settings;
    }
  }

  const MAX_WARNINGS_PER_JOB = 20;
  const earlyEventsByJob = new Map<string, EngineEvent[]>();
  const jobDoneResolvers = new Map<
    string,
    (outcome: 'completed' | 'failed' | 'cancelled') => void
  >();

  function resolveJobWaiter(jobId: string, outcome: 'completed' | 'failed' | 'cancelled') {
    const resolver = jobDoneResolvers.get(jobId);
    if (resolver) {
      jobDoneResolvers.delete(jobId);
      resolver(outcome);
    }
  }

  function persistHistoryEntry(
    jobId: string,
    status: 'completed' | 'failed' | 'cancelled',
    durationMs: number,
    wordCount: number,
    resolvedOutputDir: string | null,
    snapshot?: QueueItem
  ) {
    if (appState?.config.history_mode !== 'local_recent20') return;
    const item = snapshot ?? queue.find((q) => q.id === jobId);
    if (!item) return;
    const entry: RecentHistoryEntry = {
      id: jobId,
      file_name: extractFileName(item.fileName || item.inputPath),
      mode: item.mode,
      status,
      duration_seconds:
        Number.isFinite(durationMs) && durationMs >= 0 ? Number((durationMs / 1000).toFixed(3)) : 0,
      word_count: wordCount,
      created_at_utc: new Date().toISOString(),
      output_dir: resolvedOutputDir ?? item.outputDir ?? (parentDirOfPath(item.inputPath) || null)
    };
    void recordRecentHistory(entry)
      .then((list) => {
        if (appState?.config.history_mode === 'local_recent20') {
          recentHistory = list;
        }
      })
      .catch(() => {
        // Non-fatal metadata persistence failure
      });
  }

  function normalizeStageCode(raw: string): string {
    const key = raw.trim().toLocaleLowerCase('en-US');
    if (key === 'audio_decode' || key === 'decode') return 'decode';
    if (key === 'vad') return 'vad';
    if (key === 'vocal_sep') return 'vocal_sep';
    if (key === 'asr' || key === 'align' || key === 'asr_align') return 'asr_align';
    if (key === 'nlp_timing' || key === 'timing') return 'timing';
    if (key === 'export') return 'export';
    if (key === 'done' || key === 'completed') return 'completed';
    return key;
  }

  function localizeStage(stageCode: string): string {
    switch (stageCode) {
      case 'idle':
        return i18n.t.transcribe.stageIdle;
      case 'preparing':
        return i18n.t.transcribe.stagePreparing;
      case 'decode':
      case 'audio_decode':
        return i18n.t.transcribe.stageDecode;
      case 'vad':
        return i18n.t.transcribe.stageVad;
      case 'vocal_sep':
        return i18n.t.transcribe.stageVocalSep;
      case 'asr':
      case 'align':
      case 'asr_align':
        return i18n.t.transcribe.stageAsrAlign;
      case 'timing':
      case 'nlp_timing':
        return i18n.t.transcribe.stageTiming;
      case 'export':
        return i18n.t.transcribe.stageExport;
      case 'cancelling':
        return i18n.t.transcribe.stageCancelling;
      case 'failed':
        return i18n.t.transcribe.stageFailed;
      case 'cancelled':
        return i18n.t.transcribe.statusCancelled;
      case 'done':
      case 'completed':
        return i18n.t.transcribe.stageCompleted;
      default:
        return i18n.t.transcribe.stagePreparing;
    }
  }

  function localizeStageMessage(rawMessage: string): string | undefined {
    if (!rawMessage) return undefined;
    const ratioMatch = rawMessage.match(/\b(\d+\s*\/\s*\d+)\b/);
    if (ratioMatch) {
      return ratioMatch[1].replace(/\s+/g, '');
    }
    return undefined;
  }

  function relocalizeQueueStages() {
    if (queue.length === 0) return;
    queue = queue.map((q) => ({
      ...q,
      stage: localizeStage(q.stageCode)
    }));
  }

  function enqueuePaths(
    paths: string[],
    mode: ContentMode,
    formats: OutputFormat[],
    language: TranscriptionLanguage = selectedLanguage,
    overrides: TimingOverrides | null = timingOverrides,
    modelId: string | null = selectedModel || null
  ) {
    if (formats.length === 0) {
      pushToast(i18n.t.transcribe.needFormatWarning, 'warn');
      return;
    }
    const items: QueueItem[] = paths.map((inputPath) => ({
      id: crypto.randomUUID(),
      fileName: extractFileName(inputPath),
      inputPath,
      outputDir: appState?.config.output_dir_override || null,
      mode,
      formats: [...formats],
      language,
      modelId: modelId || null,
      timingOverrides: overrides ? { ...overrides } : null,
      status: 'queued',
      cancelling: false,
      percent: 0,
      stageCode: 'idle',
      stage: i18n.t.transcribe.stageIdle,
      warnings: [],
      outputFiles: [],
      wordCount: 0,
      sentenceCount: 0,
      durationMs: 0
    }));
    queue = [...items, ...queue];
  }

  function handleRemoveQueueItem(itemId: string) {
    const target = queue.find((q) => q.id === itemId);
    if (!target || target.status === 'running' || target.status === 'starting') return;
    queue = queue.filter((q) => q.id !== itemId);
  }

  async function handleStartItem(
    itemId: string
  ): Promise<'completed' | 'failed' | 'cancelled' | 'error'> {
    const item = queue.find((q) => q.id === itemId);
    if (!item || item.status !== 'queued') return 'error';
    if (item.formats.length === 0) {
      pushToast(i18n.t.transcribe.needFormatWarning, 'warn');
      return 'error';
    }
    // Synchronously transition to 'starting' before awaiting IPC to block double-clicks & deletion.
    queue = queue.map((q) =>
      q.id === itemId
        ? {
            ...q,
            status: 'starting',
            cancelling: false,
            stageCode: 'preparing',
            stage: i18n.t.transcribe.stagePreparing,
            stageMessage: undefined,
            warnings: [],
            errorMessage: undefined
          }
        : q
    );
    try {
      const outDir = appState?.config.output_dir_override || null;
      const jobId = await startTranscription(item.inputPath, outDir, item.mode, item.formats, {
        language: item.language ?? null,
        modelId: item.modelId ?? (selectedModel || null),
        timingOverrides: item.timingOverrides ?? null
      });
      const cancelledWhileStarting = cancelledStartingIds.delete(itemId);
      const terminalPromise = new Promise<'completed' | 'failed' | 'cancelled'>((resolve) => {
        jobDoneResolvers.set(jobId, resolve);
      });
      queue = queue.map((q) =>
        q.id === itemId
          ? {
              ...q,
              id: jobId,
              outputDir: outDir,
              status: 'running',
              cancelling: cancelledWhileStarting,
              percent: Math.max(q.percent, 5),
              stageCode: cancelledWhileStarting ? 'cancelling' : 'preparing',
              stage: cancelledWhileStarting
                ? i18n.t.transcribe.stageCancelling
                : i18n.t.transcribe.stagePreparing,
              stageMessage: undefined,
              warnings: [],
              errorMessage: undefined
            }
          : q
      );
      if (cancelledWhileStarting) {
        try {
          const sent = await cancelTranscription(jobId);
          if (!sent) {
            queue = queue.map((q) =>
              q.id === jobId
                ? {
                    ...q,
                    status: 'cancelled',
                    cancelling: false,
                    stageCode: 'cancelled',
                    stage: i18n.t.transcribe.statusCancelled
                  }
                : q
            );
            resolveJobWaiter(jobId, 'cancelled');
            pushToast(i18n.t.transcribe.jobCancelledToast, 'warn');
          }
        } catch {
          // Wait for terminal event from backend cancel watchdog if IPC threw transiently.
        }
        return await terminalPromise;
      }
      const buffered = earlyEventsByJob.get(jobId);
      if (buffered) {
        earlyEventsByJob.delete(jobId);
        for (const ev of buffered) {
          applyEngineEventToQueue(ev);
        }
      }
      pushToast(i18n.t.transcribe.jobStartedToast, 'info');
      return await terminalPromise;
    } catch (err) {
      cancelledStartingIds.delete(itemId);
      const msg = extractErrorMessage(err);
      queue = queue.map((q) =>
        q.id === itemId
          ? {
              ...q,
              status: 'failed',
              cancelling: false,
              stageCode: 'failed',
              stage: i18n.t.transcribe.stageFailed,
              errorMessage: msg
            }
          : q
      );
      persistHistoryEntry(itemId, 'failed', 0, 0, item.outputDir, item);
      pushToast(i18n.t.transcribe.jobFailedToast, 'error');
      return 'error';
    }
  }

  function handleRetryQueueItem(itemId: string) {
    const item = queue.find((q) => q.id === itemId);
    if (!item || (item.status !== 'failed' && item.status !== 'cancelled')) return;
    queue = queue.map((q) =>
      q.id === itemId
        ? {
            ...q,
            status: 'queued',
            cancelling: false,
            percent: 0,
            stageCode: 'idle',
            stage: i18n.t.transcribe.stageIdle,
            stageMessage: undefined,
            warnings: [],
            outputFiles: [],
            wordCount: 0,
            sentenceCount: 0,
            durationMs: 0,
            errorMessage: undefined
          }
        : q
    );
    void handleStartItem(itemId);
  }

  async function handleStartAll() {
    if (batchRunning) return;
    batchRunning = true;
    batchStopRequested = false;
    try {
      while (!batchStopRequested) {
        const next = queue.find((q) => q.status === 'queued');
        if (!next) break;
        if (next.formats.length === 0) {
          pushToast(i18n.t.transcribe.needFormatWarning, 'warn');
          break;
        }
        const outcome = await handleStartItem(next.id);
        if (outcome === 'cancelled' || batchStopRequested) {
          if (queue.some((q) => q.status === 'queued')) {
            pushToast(i18n.t.transcribe.batchStoppedToast, 'warn');
          }
          break;
        }
      }
    } finally {
      batchRunning = false;
      batchStopRequested = false;
    }
  }

  async function handleCancelItem(itemId: string) {
    if (batchRunning) {
      batchStopRequested = true;
    }
    const snapshot = queue.find((q) => q.id === itemId);
    queue = queue.map((q) =>
      q.id === itemId
        ? {
            ...q,
            cancelling: true,
            stageCode: 'cancelling',
            stage: i18n.t.transcribe.stageCancelling
          }
        : q
    );
    if (snapshot?.status === 'starting') {
      cancelledStartingIds.add(itemId);
      return;
    }
    try {
      const sent = await cancelTranscription(itemId);
      if (!sent) {
        queue = queue.map((q) =>
          q.id === itemId
            ? {
                ...q,
                status: 'cancelled',
                cancelling: false,
                stageCode: 'cancelled',
                stage: i18n.t.transcribe.statusCancelled
              }
            : q
        );
        persistHistoryEntry(
          itemId,
          'cancelled',
          snapshot?.durationMs ?? 0,
          0,
          snapshot?.outputDir ?? null,
          snapshot
        );
        resolveJobWaiter(itemId, 'cancelled');
        pushToast(i18n.t.transcribe.jobCancelledToast, 'warn');
      }
    } catch (err) {
      queue = queue.map((q) =>
        q.id === itemId ? { ...q, cancelling: false } : q
      );
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  function applyEngineEventToQueue(event: EngineEvent) {
    if (event.type === 'started') {
      queue = queue.map((q) =>
        q.id === event.job_id
          ? {
              ...q,
              status: 'running',
              percent: Math.max(q.percent, 8),
              stageCode: 'preparing',
              stage: i18n.t.transcribe.stagePreparing
            }
          : q
      );
    } else if (event.type === 'progress') {
      const normCode = normalizeStageCode(event.stage);
      const safeStageMsg = localizeStageMessage(event.message);
      queue = queue.map((q) =>
        q.id === event.job_id
          ? {
              ...q,
              status: 'running',
              percent: Math.min(99, Math.max(0, Math.round(event.percent))),
              stageCode: q.cancelling ? 'cancelling' : normCode,
              stage: q.cancelling ? i18n.t.transcribe.stageCancelling : localizeStage(normCode),
              stageMessage: q.cancelling ? undefined : safeStageMsg
            }
          : q
      );
    } else if (event.type === 'warning') {
      queue = queue.map((q) =>
        q.id === event.job_id
          ? {
              ...q,
              warnings:
                q.warnings.length >= MAX_WARNINGS_PER_JOB
                  ? q.warnings
                  : [...q.warnings, { code: event.code, message: event.message }]
            }
          : q
      );
    } else if (event.type === 'completed') {
      const snapshot = queue.find((q) => q.id === event.job_id);
      const resolvedOutDir =
        (event.output_files[0] ? parentDirOfPath(event.output_files[0]) : '') ||
        snapshot?.outputDir ||
        (snapshot ? parentDirOfPath(snapshot.inputPath) : '') ||
        null;
      queue = queue.map((q) =>
        q.id === event.job_id
          ? {
              ...q,
              status: 'completed',
              cancelling: false,
              percent: 100,
              stageCode: 'completed',
              stage: i18n.t.transcribe.stageCompleted,
              stageMessage: undefined,
              outputFiles: event.output_files,
              outputDir: resolvedOutDir,
              wordCount: event.word_count,
              sentenceCount: event.sentence_count,
              durationMs: event.duration_ms
            }
          : q
      );
      persistHistoryEntry(
        event.job_id,
        'completed',
        event.duration_ms,
        event.word_count,
        resolvedOutDir,
        snapshot
      );
      resolveJobWaiter(event.job_id, 'completed');
      pushToast(i18n.t.transcribe.jobCompletedToast, 'ok');
    } else if (event.type === 'failed') {
      const snapshot = queue.find((q) => q.id === event.job_id);
      const localizedError = extractErrorMessage(event.error);
      queue = queue.map((q) =>
        q.id === event.job_id
          ? {
              ...q,
              status: 'failed',
              cancelling: false,
              stageCode: 'failed',
              stage: i18n.t.transcribe.stageFailed,
              errorMessage: localizedError
            }
          : q
      );
      persistHistoryEntry(
        event.job_id,
        'failed',
        snapshot?.durationMs ?? 0,
        snapshot?.wordCount ?? 0,
        snapshot?.outputDir ?? null,
        snapshot
      );
      resolveJobWaiter(event.job_id, 'failed');
      pushToast(i18n.t.transcribe.jobFailedToast, 'error');
    } else if (event.type === 'cancelled') {
      const snapshot = queue.find((q) => q.id === event.job_id);
      queue = queue.map((q) =>
        q.id === event.job_id
          ? {
              ...q,
              status: 'cancelled',
              cancelling: false,
              stageCode: 'cancelled',
              stage: i18n.t.transcribe.statusCancelled
            }
          : q
      );
      persistHistoryEntry(
        event.job_id,
        'cancelled',
        snapshot?.durationMs ?? 0,
        snapshot?.wordCount ?? 0,
        snapshot?.outputDir ?? null,
        snapshot
      );
      resolveJobWaiter(event.job_id, 'cancelled');
      pushToast(i18n.t.transcribe.jobCancelledToast, 'warn');
    }
  }

  function handleEngineEvent(event: EngineEvent) {
    if (event.type === 'pong') return;
    const exists = queue.some((q) => q.id === event.job_id);
    if (!exists) {
      if (event.type === 'completed' || event.type === 'failed' || event.type === 'cancelled') {
        const list = earlyEventsByJob.get(event.job_id) ?? [];
        earlyEventsByJob.set(event.job_id, [...list, event]);
        return;
      }
      const list = earlyEventsByJob.get(event.job_id) ?? [];
      if (list.length < 32) {
        earlyEventsByJob.set(event.job_id, [...list, event]);
      }
      return;
    }
    applyEngineEventToQueue(event);
  }

  async function handleImportGlossary(): Promise<string | null> {
    const path = await pickGlossaryFile();
    if (!path) return null;
    try {
      const res = await importGlossaryFile(path);
      if (appState) {
        appState = { ...appState, config: res.config };
      }
      pushToast(`${i18n.t.transcribe.glossaryLoadedToast} (+${res.imported_count})`, 'ok');
      return res.file_name;
    } catch (err) {
      const detail = extractErrorMessage(err);
      pushToast(`${i18n.t.transcribe.glossaryLoadError} (${detail})`, 'error');
      return null;
    }
  }

  async function handleOpenOutputFolder(item: QueueItem) {
    const folder =
      item.outputDir ||
      (item.outputFiles[0] ? parentDirOfPath(item.outputFiles[0]) : '') ||
      parentDirOfPath(item.inputPath);
    if (!folder) {
      pushToast(i18n.t.transcribe.openOutputFolderError, 'error');
      return;
    }
    try {
      await openOutputFolder(folder);
    } catch (err) {
      const detail = extractErrorMessage(err);
      pushToast(`${i18n.t.transcribe.openOutputFolderError} (${detail})`, 'error');
    }
  }

  $effect(() => {
    void activeTab;
    mainScrollEl?.scrollTo({ top: 0 });
  });

  async function handleSaveConfig(next: AppConfig) {
    try {
      const saved = await saveAppConfig(next);
      if (appState) {
        appState = { ...appState, config: saved };
      }
      if (saved.history_mode !== 'local_recent20') {
        recentHistory = [];
      } else {
        try {
          recentHistory = await loadRecentHistory();
        } catch {
          recentHistory = [];
        }
      }
      i18n.setLanguage(saved.ui_language);
      applyTheme(saved.ui_theme);
      relocalizeQueueStages();
      pushToast(i18n.t.settings.configSavedToast, 'ok');
    } catch (err) {
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleAddGlossaryTerm(wrong: string, correct: string) {
    if (!appState) return;
    const w = wrong.trim();
    const c = correct.trim();
    if (!w || !c) return;
    const norm = w.toLocaleLowerCase('tr-TR');
    const duplicate = appState.config.glossary.some(
      (g) => g.wrong.trim().toLocaleLowerCase('tr-TR') === norm
    );
    if (duplicate) {
      pushToast(i18n.t.extra.settings.glossaryDuplicateToast, 'warn');
      return;
    }
    const nextCfg: AppConfig = {
      ...appState.config,
      glossary: [
        ...appState.config.glossary,
        { wrong: w, correct: c, case_sensitive: false, whole_word: true }
      ]
    };
    try {
      const saved = await saveAppConfig(nextCfg);
      if (appState) {
        appState = { ...appState, config: saved };
      }
      pushToast(i18n.t.extra.preview.glossaryTermAddedToast, 'ok');
    } catch (err) {
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleResetConfig() {
    try {
      const reset = await resetAppConfig();
      if (appState) {
        appState = { ...appState, config: reset };
      }
      selectedMode = reset.default_mode;
      selectedModel = reset.default_model ?? '';
      selectedFormats = [...reset.default_formats];
      recentHistory = [];
      i18n.setLanguage(reset.ui_language);
      applyTheme(reset.ui_theme);
      relocalizeQueueStages();
      pushToast(i18n.t.settings.configResetToast, 'ok');
    } catch (err) {
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleClearRecentHistory() {
    try {
      await clearRecentHistory();
      recentHistory = [];
      pushToast(i18n.t.settings.historyClearedToast, 'ok');
    } catch (err) {
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleOpenRecentFolder(entry: RecentHistoryEntry) {
    if (!entry.output_dir) {
      pushToast(i18n.t.transcribe.openOutputFolderError, 'error');
      return;
    }
    try {
      await openOutputFolder(entry.output_dir);
    } catch (err) {
      const detail = extractErrorMessage(err);
      pushToast(`${i18n.t.transcribe.openOutputFolderError} (${detail})`, 'error');
    }
  }

  async function handleSaveSecurity(next: SecurityConfig) {
    try {
      const saved = await saveSecurityConfig(next);
      if (appState) {
        appState = { ...appState, security: saved };
      }
      pushToast(i18n.t.mcp.securitySavedToast, 'ok');
    } catch (err) {
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleToggleLanguage() {
    const prevLang = i18n.lang;
    const nextLang: UiLanguage = prevLang === 'tr' ? 'en' : 'tr';
    i18n.setLanguage(nextLang);
    relocalizeQueueStages();
    if (!appState) return;
    const prevCfg = appState.config;
    const nextCfg: AppConfig = { ...prevCfg, ui_language: nextLang };
    appState = { ...appState, config: nextCfg };
    try {
      const saved = await saveAppConfig(nextCfg);
      if (appState) {
        appState = { ...appState, config: saved };
      }
    } catch (err) {
      i18n.setLanguage(prevLang);
      relocalizeQueueStages();
      if (appState) {
        appState = { ...appState, config: prevCfg };
      }
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleToggleTheme() {
    const prevTheme = appState?.config.ui_theme ?? 'dark';
    const nextTheme: UiTheme = resolvedTheme === 'dark' ? 'light' : 'dark';
    applyTheme(nextTheme);
    if (!appState) return;
    const prevCfg = appState.config;
    const nextCfg: AppConfig = { ...prevCfg, ui_theme: nextTheme };
    appState = { ...appState, config: nextCfg };
    try {
      const saved = await saveAppConfig(nextCfg);
      if (appState) {
        appState = { ...appState, config: saved };
      }
    } catch (err) {
      applyTheme(prevTheme);
      if (appState) {
        appState = { ...appState, config: prevCfg };
      }
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  async function handleModelChange(modelId: string) {
    selectedModel = modelId;
    if (!appState) return;
    const nextModel = modelId.trim() || null;
    if ((appState.config.default_model ?? null) === nextModel) return;
    const nextCfg: AppConfig = { ...appState.config, default_model: nextModel };
    appState = { ...appState, config: nextCfg };
    try {
      const saved = await saveAppConfig(nextCfg);
      if (appState) {
        appState = { ...appState, config: saved };
      }
    } catch {
      // Non-fatal preference persistence failure; in-memory selection still applies.
    }
  }

  async function refreshModelsList() {
    try {
      const [nextModels, nextState] = await Promise.all([listModels(), getAppState()]);
      models = nextModels;
      modelsLoadFailed = false;
      modelsLoaded = true;
      appState = nextState;
    } catch (err) {
      modelsLoadFailed = true;
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  function applyLoadedPreviewDocument(
    doc: DmmDocument,
    nextDir: string,
    nextStem: string,
    nextSourcePath: string | null,
    notifyLoaded = false
  ) {
    if (Object.keys(previewPendingEdits).length > 0 && activeDocument !== null) {
      pendingPreviewReplacement = {
        document: doc,
        outputDir: nextDir,
        stem: nextStem,
        sourcePath: nextSourcePath,
        notifyLoaded
      };
      activeTab = 'preview';
      return;
    }
    pendingPreviewReplacement = null;
    previewPendingEdits = {};
    activeDocument = doc;
    activePreviewSourcePath = nextSourcePath;
    activeStem = nextStem;
    if (nextDir) {
      activeOutputDir = nextDir;
    }
    activeTab = 'preview';
    if (notifyLoaded) {
      pushToast(i18n.t.preview.docLoadedToast, 'ok');
    }
  }

  function confirmPendingPreviewReplacement() {
    const next = pendingPreviewReplacement;
    if (!next) return;
    pendingPreviewReplacement = null;
    previewPendingEdits = {};
    activeDocument = next.document;
    activePreviewSourcePath = next.sourcePath;
    activeStem = next.stem;
    if (next.outputDir) {
      activeOutputDir = next.outputDir;
    }
    if (next.notifyLoaded) {
      pushToast(i18n.t.preview.docLoadedToast, 'ok');
    }
  }

  function cancelPendingPreviewReplacement() {
    pendingPreviewReplacement = null;
  }

  async function handleOpenQueuePreview(item: QueueItem) {
    const timingPath = item.outputFiles.find((f) =>
      f.toLowerCase().endsWith('_veri_timing.json')
    );
    if (!timingPath) {
      pushToast(i18n.t.transcribe.noDmmPackageToast, 'warn');
      return;
    }
    try {
      const doc = await loadDmmDocument(timingPath);
      const fname = extractFileName(timingPath);
      const nextStem = fname.replace(/_veri_timing\.json$/i, '') || 'whixpi_export';
      const dir = parentDirOfPath(timingPath);
      applyLoadedPreviewDocument(doc, dir, nextStem, item.inputPath || null, false);
    } catch (err) {
      pushToast(extractErrorMessage(err), 'error');
    }
  }

  onMount(() => {
    browserPreviewMode = !isTauriRuntime();
    let disposed = false;
    let unlistenEvents: (() => void) | null = null;
    let unlistenDrag: (() => void) | null = null;
    const unlistenModelProgress = modelDownloads.attachProgressListener();

    const mediaQuery = window.matchMedia('(prefers-color-scheme: light)');
    const handleSystemThemeChange = () => {
      if ((appState?.config.ui_theme ?? 'dark') === 'system') {
        applyTheme('system');
      }
    };
    mediaQuery.addEventListener('change', handleSystemThemeChange);

    (async () => {
      try {
        const state = await getAppState();
        if (disposed) return;
        appState = state;
        selectedMode = state.config.default_mode;
        selectedModel = state.config.default_model ?? '';
        selectedFormats = [...state.config.default_formats];
        i18n.setLanguage(state.config.ui_language);
        applyTheme(state.config.ui_theme);

        try {
          const loadedModels = await listModels();
          if (disposed) return;
          models = loadedModels;
          modelsLoadFailed = false;
        } catch (err) {
          if (disposed) return;
          modelsLoadFailed = true;
          pushToast(extractErrorMessage(err), 'error');
        } finally {
          if (!disposed) modelsLoaded = true;
        }

        if (state.config.history_mode === 'local_recent20') {
          try {
            const history = await loadRecentHistory();
            if (!disposed) recentHistory = history;
          } catch {
            if (!disposed) recentHistory = [];
          }
        }
      } catch (err) {
        if (disposed) return;
        modelsLoadFailed = true;
        modelsLoaded = true;
        pushToast(extractErrorMessage(err), 'error');
      }

      if (disposed) return;
      const engineUnlisten = await subscribeEngineEvents(handleEngineEvent);
      if (disposed) {
        engineUnlisten();
        return;
      }
      unlistenEvents = engineUnlisten;

      if (isTauriRuntime()) {
        try {
          const dragUnlisten = await getCurrentWebview().onDragDropEvent(async (ev) => {
            if (disposed) return;
            if (ev.payload.type === 'enter' || ev.payload.type === 'over') {
              isDragOverWindow = true;
            } else if (ev.payload.type === 'leave') {
              isDragOverWindow = false;
            } else if (ev.payload.type === 'drop') {
              isDragOverWindow = false;
              const paths = ev.payload.paths;
              if (paths.length === 1 && paths[0].toLowerCase().endsWith('.json')) {
                try {
                  const doc = await loadDmmDocument(paths[0]);
                  if (disposed) return;
                  const nextStem =
                    extractFileName(paths[0]).replace(/(_veri_timing|_veri)?\.json$/i, '') ||
                    'whixpi_export';
                  const droppedDir = parentDirOfPath(paths[0]);
                  applyLoadedPreviewDocument(doc, droppedDir, nextStem, null, true);
                } catch (err) {
                  if (!disposed) {
                    pushToast(extractErrorMessage(err) || i18n.t.errors.invalidPath, 'error');
                  }
                }
              } else if (paths.length > 0 && appState) {
                enqueuePaths(
                  paths,
                  selectedMode,
                  selectedFormats,
                  selectedLanguage,
                  timingOverrides,
                  selectedModel || null
                );
                activeTab = 'transcribe';
              }
            }
          });
          if (disposed) {
            dragUnlisten();
            return;
          }
          unlistenDrag = dragUnlisten;
        } catch {
          // Graceful fallback if drag-drop listener unavailable
        }
      }
    })();

    return () => {
      disposed = true;
      mediaQuery.removeEventListener('change', handleSystemThemeChange);
      unlistenModelProgress();
      if (unlistenEvents) unlistenEvents();
      if (unlistenDrag) unlistenDrag();
    };
  });

  const hardwareBadgeText = $derived.by(() => {
    if (!appState) return '';
    const hw = appState.hardware;
    if (hw.gpu_name && hw.total_vram_mb > 0) {
      return `${hw.gpu_name} · ${(hw.free_vram_mb / 1024).toFixed(1)}/${(hw.total_vram_mb / 1024).toFixed(1)} GB ${i18n.t.app.vramShort}`;
    }
    return `${i18n.t.app.cpuFallback} · ${Math.round(hw.total_ram_mb / 1024)} GB ${i18n.t.app.ramShort}`;
  });

  const hasVadInstalled = $derived(
    models.some((m) => m.id === 'silero-vad-v6.2' && m.installed && m.verified)
  );
  const hasAsrInstalled = $derived(
    models.some((m) => {
      if (!m.installed || !m.verified) return false;
      if (m.id === 'qitv-asr-tr-parakeet') return true;
      if (m.id === 'bitig-large-v1.0-q5_0') return appState?.whisper_cli_found === true;
      if (m.id === 'nizarcan-parakeet-tr-en-0.6b') return appState?.transcribe_cli_found === true;
      return m.kind.toLocaleLowerCase('en-US').includes('asr');
    })
  );
  const needsStarterPack = $derived(
    !modelsLoadFailed && models.length > 0 && (!hasVadInstalled || !hasAsrInstalled)
  );

  type SidebarStatusTone = 'ok' | 'warn' | 'accent' | 'danger' | 'muted';

  const sidebarStatus = $derived.by((): {
    tone: SidebarStatusTone;
    icon: 'check' | 'warn' | 'audio';
    label: string;
    tooltip: string;
    targetTab: NavTab | null;
  } => {
    const activeJob = queue.find(
      (q) => q.status === 'running' || q.status === 'starting'
    );
    if (activeJob) {
      const pct = Math.min(99, Math.max(0, Math.round(activeJob.percent)));
      const label =
        i18n.lang === 'tr'
          ? `${i18n.t.app.statusProcessing} · %${pct}`
          : `${i18n.t.app.statusProcessing} · ${pct}%`;
      return {
        tone: 'accent',
        icon: 'audio',
        label,
        tooltip: i18n.t.tooltips.sidebarStatusProcessing,
        targetTab: 'transcribe'
      };
    }
    if (appState && !appState.engine_available && !browserPreviewMode) {
      return {
        tone: 'danger',
        icon: 'warn',
        label: i18n.t.app.statusEngineMissing,
        tooltip: i18n.t.tooltips.sidebarStatusEngineMissing,
        targetTab: 'settings'
      };
    }
    if (modelsLoadFailed) {
      return {
        tone: 'warn',
        icon: 'warn',
        label: i18n.t.app.statusModelsCheckFailed,
        tooltip: i18n.t.tooltips.sidebarStatusModelsCheckFailed,
        targetTab: 'models'
      };
    }
    if (needsStarterPack) {
      return {
        tone: 'warn',
        icon: 'warn',
        label: i18n.t.app.statusModelsNeeded,
        tooltip: i18n.t.tooltips.sidebarStatusModelsNeeded,
        targetTab: 'models'
      };
    }
    if (!appState || !modelsLoaded) {
      return {
        tone: 'muted',
        icon: 'audio',
        label: i18n.t.app.statusChecking,
        tooltip: '',
        targetTab: null
      };
    }
    return {
      tone: 'ok',
      icon: 'check',
      label: i18n.t.app.statusReady,
      tooltip: i18n.t.tooltips.sidebarStatusReady,
      targetTab: null
    };
  });

  function sidebarStatusStyle(tone: SidebarStatusTone): string {
    switch (tone) {
      case 'ok':
        return 'background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);';
      case 'warn':
        return 'background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);';
      case 'accent':
        return 'background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);';
      case 'danger':
        return 'background: var(--danger-soft); border-color: var(--danger-border); color: var(--danger);';
      case 'muted':
        return 'background: var(--bg-surface-elevated); border-color: var(--border-subtle); color: var(--text-muted);';
    }
  }
</script>

<a
  href="#main-content"
  class="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-50 focus:rounded-md focus:px-3 focus:py-2"
  style="background: var(--accent); color: var(--accent-ink);"
>
  {i18n.t.app.skipToContent}
</a>

<div class="flex h-full overflow-hidden" style="background: var(--bg-canvas); color: var(--text-primary);">
  <!-- Calm Sidebar -->
  <aside
    class="flex w-60 shrink-0 flex-col border-r"
    style="background: var(--bg-sidebar); border-color: var(--border-subtle);"
  >
    <div class="flex items-center gap-3 px-5 pt-5 pb-4">
      <div
        class="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border"
        style="background: var(--bg-surface-elevated); border-color: var(--accent-border); color: var(--accent);"
      >
        <Icon name="audio" size={20} />
      </div>
      <div class="min-w-0 flex-1">
        <div class="text-base font-bold tracking-tight">{i18n.t.app.name}</div>
        <div class="truncate text-xs" style="color: var(--text-muted);">
          {i18n.t.nav.versionLabel} {appState?.app_version ?? '1.0.0'}
        </div>
      </div>
    </div>

    <nav class="flex flex-1 flex-col gap-1 px-3 py-2" aria-label={i18n.t.nav.ariaLabel}>
      {#each navItems as item (item.id)}
        <button
          type="button"
          class="flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left text-sm font-medium transition-colors"
          style="
            background: {activeTab === item.id ? 'var(--accent-soft)' : 'transparent'};
            color: {activeTab === item.id ? 'var(--accent)' : 'var(--text-secondary)'};
            border: 1px solid {activeTab === item.id ? 'var(--accent-border)' : 'transparent'};
          "
          aria-current={activeTab === item.id ? 'page' : undefined}
          onclick={() => (activeTab = item.id)}
        >
          <Icon name={item.icon} size={18} />
          <span class="truncate">{navLabel(item.id)}</span>
        </button>
      {/each}
    </nav>

    <div class="border-t p-3.5" style="border-color: var(--border-subtle);">
      {#if sidebarStatus.targetTab}
        <button
          type="button"
          class="flex w-full cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-xs transition-opacity hover:opacity-90"
          style={sidebarStatusStyle(sidebarStatus.tone)}
          use:tooltip={sidebarStatus.tooltip}
          onclick={() => {
            if (sidebarStatus.targetTab) activeTab = sidebarStatus.targetTab;
          }}
        >
          <Icon name={sidebarStatus.icon} size={14} class="shrink-0" />
          <span class="truncate font-medium tabular-nums">{sidebarStatus.label}</span>
        </button>
      {:else}
        <div
          class="flex items-center gap-2 rounded-lg border px-2.5 py-2 text-xs"
          style={sidebarStatusStyle(sidebarStatus.tone)}
          use:tooltip={sidebarStatus.tooltip}
        >
          <Icon name={sidebarStatus.icon} size={14} class="shrink-0" />
          <span class="truncate font-medium tabular-nums">{sidebarStatus.label}</span>
        </div>
      {/if}
      {#if appState?.portable_mode}
        <div
          class="mt-2 flex items-center gap-1.5 px-1 text-[11px]"
          style="color: var(--text-muted);"
          use:tooltip={i18n.t.tooltips.portableMode}
        >
          <Icon name="folder" size={12} class="shrink-0" />
          <span class="truncate font-medium">
            {i18n.t.app.portableModeLabel}
          </span>
        </div>
      {/if}
    </div>
  </aside>

  <!-- Main Workspace -->
  <div class="flex min-w-0 flex-1 flex-col overflow-hidden">
    <header
      class="flex shrink-0 items-center justify-between gap-4 border-b px-6 py-3"
      style="background: var(--bg-surface); border-color: var(--border-subtle);"
    >
      <div class="flex min-w-0 items-center gap-3">
        <span class="truncate text-sm font-medium" style="color: var(--text-secondary);">
          {i18n.t.app.tagline}
        </span>
        {#if hardwareBadgeText}
          <span
            class="hidden truncate rounded-md border px-2 py-0.5 text-xs font-mono-tabular lg:inline-block"
            style="background: var(--bg-surface-elevated); border-color: var(--border-subtle); color: var(--text-muted);"
          >
            {hardwareBadgeText}
          </span>
        {/if}
      </div>

      <div class="flex shrink-0 items-center gap-2">
        <button
          type="button"
          class="btn-secondary px-2.5 py-1.5 text-xs font-semibold"
          aria-label={i18n.t.app.langToggleAria}
          onclick={handleToggleLanguage}
        >
          {i18n.lang === 'tr' ? i18n.t.app.langTr : i18n.t.app.langEn}
        </button>
        <button
          type="button"
          class="btn-secondary flex items-center justify-center p-1.5"
          aria-label={i18n.t.app.themeToggleAria}
          onclick={handleToggleTheme}
        >
          {#if resolvedTheme === 'light'}
            <Icon name="moon" size={16} />
          {:else}
            <Icon name="sun" size={16} />
          {/if}
        </button>
      </div>
    </header>

    {#if browserPreviewMode}
      <div
        class="shrink-0 border-b px-6 py-1.5 text-xs"
        style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
      >
        {i18n.t.app.mockPreviewBanner}
      </div>
    {:else if appState && !appState.engine_available}
      <div
        class="shrink-0 border-b px-6 py-1.5 text-xs"
        style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
      >
        {i18n.t.app.engineMissingBanner}
      </div>
    {/if}

    <main id="main-content" bind:this={mainScrollEl} class="flex-1 overflow-y-auto px-6 py-5">
      {#if appState}
        {#if activeTab === 'transcribe'}
          <TranscribeView
            config={appState.config}
            {models}
            {queue}
            {recentHistory}
            {batchRunning}
            {selectedMode}
            {selectedLanguage}
            {selectedModel}
            {selectedFormats}
            {timingOverrides}
            {needsStarterPack}
            whisperCliFound={appState.whisper_cli_found ?? false}
            transcribeCliFound={appState.transcribe_cli_found ?? false}
            onModeChange={(mode) => (selectedMode = mode)}
            onLanguageChange={(lang) => (selectedLanguage = lang)}
            onModelChange={(modelId) => void handleModelChange(modelId)}
            onFormatsChange={(formats) => (selectedFormats = formats)}
            onTimingOverridesChange={(ov) => (timingOverrides = ov)}
            onGoToModels={() => (activeTab = 'models')}
            onEnqueue={enqueuePaths}
            onStartItem={handleStartItem}
            onRetryItem={handleRetryQueueItem}
            onStartAll={handleStartAll}
            onCancelItem={handleCancelItem}
            onRemoveItem={handleRemoveQueueItem}
            onClearCompleted={() =>
              (queue = queue.filter(
                (q) => q.status === 'queued' || q.status === 'starting' || q.status === 'running'
              ))}
            onOpenPreview={handleOpenQueuePreview}
            onOpenOutputFolder={handleOpenOutputFolder}
            onOpenRecentFolder={handleOpenRecentFolder}
            onClearRecentHistory={handleClearRecentHistory}
            onImportGlossary={handleImportGlossary}
            onUpdateConfig={handleSaveConfig}
          />
        {:else if activeTab === 'preview'}
          <PreviewView
            document={activeDocument}
            outputFormats={selectedFormats}
            outputDir={activeOutputDir}
            stem={activeStem}
            sourcePath={activePreviewSourcePath}
            pendingEdits={previewPendingEdits}
            hasPendingReplacement={pendingPreviewReplacement !== null}
            onPendingEditsChange={(next) => (previewPendingEdits = next)}
            onConfirmReplacement={confirmPendingPreviewReplacement}
            onCancelReplacement={cancelPendingPreviewReplacement}
            onAddGlossaryTerm={handleAddGlossaryTerm}
            onDocumentChange={(doc, nextDir, nextStem, nextSourcePath) => {
              pendingPreviewReplacement = null;
              activeDocument = doc;
              if (nextDir) activeOutputDir = nextDir;
              if (nextStem) activeStem = nextStem;
              if (nextSourcePath !== undefined) activePreviewSourcePath = nextSourcePath;
            }}
            onToast={pushToast}
          />
        {:else if activeTab === 'models'}
          <ModelsView
            {models}
            modelsDir={appState.models_dir}
            hardware={appState.hardware}
            whisperCliFound={appState.whisper_cli_found ?? false}
            whisperCliBackend={appState.whisper_cli_backend ?? null}
            transcribeCliFound={appState.transcribe_cli_found ?? false}
            onRefresh={refreshModelsList}
            onToast={pushToast}
          />
        {:else if activeTab === 'mcp'}
          <McpBridgeView
            security={appState.security}
            onSaveSecurity={handleSaveSecurity}
            onToast={pushToast}
          />
        {:else if activeTab === 'settings'}
          <SettingsPrivacyView
            config={appState.config}
            recentHistoryCount={recentHistory.length}
            onSaveConfig={handleSaveConfig}
            onResetConfig={handleResetConfig}
            onClearRecentHistory={handleClearRecentHistory}
            onToast={pushToast}
          />
        {/if}
      {/if}
    </main>
  </div>
</div>

{#if isDragOverWindow}
  <div
    class="pointer-events-none fixed inset-0 z-40 flex items-center justify-center p-8"
    style="background: rgba(20, 19, 17, 0.72);"
  >
    <div
      class="flex max-w-md flex-col items-center gap-3 rounded-2xl border-2 border-dashed p-10 text-center"
      style="background: var(--bg-surface); border-color: var(--accent);"
    >
      <span style="color: var(--accent);"><Icon name="upload" size={32} /></span>
      <h2 class="text-lg font-semibold">{i18n.t.app.dropOverlayTitle}</h2>
      <p class="text-sm" style="color: var(--text-secondary);">
        {i18n.t.app.dropOverlaySubtitle}
      </p>
    </div>
  </div>
{/if}

<ToastHost {toasts} onDismiss={dismissToast} dismissLabel={i18n.t.settings.diagCloseButton} />
<TooltipHost />
