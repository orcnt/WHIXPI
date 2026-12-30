<script lang="ts">
  import { i18n } from '../i18n/index.svelte';
  import { isTauriRuntime, pickMediaFiles, pickOutputDir } from '../api';
  import { tooltip } from '../tooltip';
  import type {
    AppConfig,
    ContentMode,
    ModelStatusDto,
    OutputFormat,
    QueueItem,
    RecentHistoryEntry,
    TimingOverrides,
    TranscriptionLanguage
  } from '../types';
  import Icon from './Icon.svelte';

  interface Props {
    config: AppConfig;
    models?: ModelStatusDto[];
    queue: QueueItem[];
    recentHistory: RecentHistoryEntry[];
    batchRunning: boolean;
    selectedMode?: ContentMode;
    selectedLanguage?: TranscriptionLanguage;
    selectedModel?: string;
    selectedFormats?: OutputFormat[];
    timingOverrides?: TimingOverrides | null;
    needsStarterPack?: boolean;
    whisperCliFound?: boolean;
    transcribeCliFound?: boolean;
    onModeChange?: (mode: ContentMode) => void;
    onLanguageChange?: (language: TranscriptionLanguage) => void;
    onModelChange?: (modelId: string) => void;
    onFormatsChange?: (formats: OutputFormat[]) => void;
    onTimingOverridesChange?: (overrides: TimingOverrides | null) => void;
    onGoToModels?: () => void;
    onEnqueue: (
      paths: string[],
      mode: ContentMode,
      formats: OutputFormat[],
      language: TranscriptionLanguage,
      timingOverrides: TimingOverrides | null,
      modelId?: string | null
    ) => void;
    onStartItem: (itemId: string) => void;
    onRetryItem?: (itemId: string) => void;
    onStartAll: () => void;
    onCancelItem: (itemId: string) => void;
    onRemoveItem: (itemId: string) => void;
    onClearCompleted: () => void;
    onOpenPreview: (item: QueueItem) => void;
    onOpenOutputFolder: (item: QueueItem) => void;
    onOpenRecentFolder: (entry: RecentHistoryEntry) => void;
    onClearRecentHistory: () => Promise<void>;
    onImportGlossary: () => Promise<string | null>;
    onUpdateConfig: (next: AppConfig) => Promise<void>;
  }

  let {
    config,
    models = [],
    queue,
    recentHistory,
    batchRunning,
    selectedMode: propMode,
    selectedLanguage: propLanguage,
    selectedModel: propModel,
    selectedFormats: propFormats,
    timingOverrides: propTimingOverrides = null,
    needsStarterPack = false,
    whisperCliFound = false,
    transcribeCliFound = false,
    onModeChange,
    onLanguageChange,
    onModelChange,
    onFormatsChange,
    onTimingOverridesChange,
    onGoToModels,
    onEnqueue,
    onStartItem,
    onRetryItem,
    onStartAll,
    onCancelItem,
    onRemoveItem,
    onClearCompleted,
    onOpenPreview,
    onOpenOutputFolder,
    onOpenRecentFolder,
    onClearRecentHistory,
    onImportGlossary,
    onUpdateConfig
  }: Props = $props();

  const showSampleButton = !isTauriRuntime();

  const TIMING_BOUNDS = {
    bridgeMs: { min: 0, max: 5000 },
    wordBridgeMs: { min: 0, max: 5000 },
    baseLimit: { min: 10, max: 2000 },
    maxLines: { min: 0, max: 20 },
    maxWords: { min: 0, max: 500 }
  } as const;

  // Mirrors `ContentMode::preset()` in `crates/whixpi-core/src/mode.rs` 1:1 so empty
  // inputs display the live mode's actual defaults instead of a generic placeholder.
  const MODE_TIMING_DEFAULTS: Record<
    ContentMode,
    { bridgeMs: string; wordBridgeMs: string; baseLimit: string; maxLines: string }
  > = {
    video: { bridgeMs: '100', wordBridgeMs: '50', baseLimit: '75', maxLines: '2' },
    film: { bridgeMs: '80', wordBridgeMs: '40', baseLimit: '84', maxLines: '2' },
    music: { bridgeMs: '50', wordBridgeMs: '30', baseLimit: '84', maxLines: '2' },
    podcast: { bridgeMs: '120', wordBridgeMs: '50', baseLimit: '75', maxLines: '2' }
  };

  let localMode = $state<ContentMode>('video');
  let localLanguage = $state<TranscriptionLanguage>('tr');
  let localModel = $state<string>('');
  let localFormats = $state<OutputFormat[]>([
    'dmm_package',
    'sentence_srt',
    'word_srt',
    'plain_txt'
  ]);
  let advancedTimingOpen = $state(false);
  let overrideBridgeMs = $state('');
  let overrideWordBridgeMs = $state('');
  let overrideBaseLimit = $state('');
  let overrideMaxLines = $state('');
  let overrideMaxWords = $state('');
  let outputDir = $state<string>('');
  let lastSyncedOutputDir = $state<string>('');
  let lastGlossaryFile = $state<string>('');
  let isHoveringDropzone = $state(false);
  let expandedWarningsId = $state<string | null>(null);
  let initialized = $state(false);

  const activeMode = $derived(propMode ?? localMode);
  const activeLanguage = $derived(propLanguage ?? localLanguage);
  const activeModel = $derived(propModel ?? localModel);
  const activeFormats = $derived(propFormats ?? localFormats);

  function setModel(modelId: string) {
    localModel = modelId;
    onModelChange?.(modelId);
  }

  function isModelInstalled(id: string): boolean {
    return models.some((m) => m.id === id && m.installed);
  }

  function modelOptionSuffix(id: string): string {
    if (!isModelInstalled(id)) return ` (${i18n.t.transcribe.modelNotInstalledTag})`;
    if (id === 'bitig-large-v1.0-q5_0' && !whisperCliFound) {
      return ` (${i18n.t.transcribe.modelRunnerMissingTag})`;
    }
    if (id === 'nizarcan-parakeet-tr-en-0.6b' && !transcribeCliFound) {
      return ` (${i18n.t.transcribe.modelRunnerMissingTag})`;
    }
    return '';
  }

  const selectedModelMissing = $derived.by(() => {
    if (!activeModel) return false;
    if (!isModelInstalled(activeModel)) return true;
    if (activeModel === 'bitig-large-v1.0-q5_0' && !whisperCliFound) return true;
    if (activeModel === 'nizarcan-parakeet-tr-en-0.6b' && !transcribeCliFound) return true;
    return false;
  });

  function setMode(mode: ContentMode) {
    localMode = mode;
    onModeChange?.(mode);
  }

  function setLanguage(lang: TranscriptionLanguage) {
    localLanguage = lang;
    onLanguageChange?.(lang);
  }

  function setFormats(formats: OutputFormat[]) {
    localFormats = formats;
    onFormatsChange?.(formats);
  }

  function parseBoundedInt(
    raw: string,
    bounds: { min: number; max: number }
  ): { value: number | undefined; invalid: boolean } {
    const trimmed = raw.trim();
    if (!trimmed) return { value: undefined, invalid: false };
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed) || !Number.isInteger(parsed)) {
      return { value: undefined, invalid: true };
    }
    if (parsed < bounds.min || parsed > bounds.max) {
      return { value: undefined, invalid: true };
    }
    return { value: parsed, invalid: false };
  }

  function applyTimingPreset(preset: 'default' | 'reels' | 'youtube' | 'netflix' | 'raw') {
    if (preset === 'default') {
      overrideBridgeMs = '';
      overrideWordBridgeMs = '';
      overrideBaseLimit = '';
      overrideMaxLines = '';
      overrideMaxWords = '';
    } else if (preset === 'reels') {
      overrideMaxLines = '1';
      overrideBaseLimit = '24';
      overrideBridgeMs = '150';
      overrideWordBridgeMs = '80';
      overrideMaxWords = '';
    } else if (preset === 'youtube') {
      overrideMaxLines = '2';
      overrideBaseLimit = '75';
      overrideBridgeMs = '100';
      overrideWordBridgeMs = '50';
      overrideMaxWords = '';
    } else if (preset === 'netflix') {
      overrideMaxLines = '2';
      overrideBaseLimit = '84';
      overrideBridgeMs = '80';
      overrideWordBridgeMs = '40';
      overrideMaxWords = '';
    } else if (preset === 'raw') {
      overrideMaxLines = '0';
      overrideBridgeMs = '0';
      overrideWordBridgeMs = '0';
      overrideBaseLimit = '';
      overrideMaxWords = '';
    }
  }

  const timingValidation = $derived.by(() => {
    const bridge = parseBoundedInt(overrideBridgeMs, TIMING_BOUNDS.bridgeMs);
    const wordBridge = parseBoundedInt(overrideWordBridgeMs, TIMING_BOUNDS.wordBridgeMs);
    const baseLimit = parseBoundedInt(overrideBaseLimit, TIMING_BOUNDS.baseLimit);
    const maxLines = parseBoundedInt(overrideMaxLines, TIMING_BOUNDS.maxLines);
    const maxWords = parseBoundedInt(overrideMaxWords, TIMING_BOUNDS.maxWords);

    const out: TimingOverrides = {};
    if (bridge.value !== undefined) out.bridge_ms = bridge.value;
    if (wordBridge.value !== undefined) out.word_bridge_ms = wordBridge.value;
    if (baseLimit.value !== undefined) out.base_limit = baseLimit.value;
    if (maxLines.value !== undefined) out.max_lines = maxLines.value;
    if (maxWords.value !== undefined) out.max_words = maxWords.value;

    const invalidLabels: string[] = [];
    if (bridge.invalid) {
      invalidLabels.push(
        `${i18n.t.transcribe.overrideBridgeMs} [${TIMING_BOUNDS.bridgeMs.min}–${TIMING_BOUNDS.bridgeMs.max}]`
      );
    }
    if (wordBridge.invalid) {
      invalidLabels.push(
        `${i18n.t.transcribe.overrideWordBridgeMs} [${TIMING_BOUNDS.wordBridgeMs.min}–${TIMING_BOUNDS.wordBridgeMs.max}]`
      );
    }
    if (baseLimit.invalid) {
      invalidLabels.push(
        `${i18n.t.transcribe.overrideBaseLimit} [${TIMING_BOUNDS.baseLimit.min}–${TIMING_BOUNDS.baseLimit.max}]`
      );
    }
    if (maxLines.invalid) {
      invalidLabels.push(
        `${i18n.t.transcribe.overrideMaxLines} [${TIMING_BOUNDS.maxLines.min}–${TIMING_BOUNDS.maxLines.max}]`
      );
    }
    if (maxWords.invalid) {
      invalidLabels.push(
        `${i18n.t.transcribe.overrideMaxWords} [${TIMING_BOUNDS.maxWords.min}–${TIMING_BOUNDS.maxWords.max}]`
      );
    }

    return {
      overrides: Object.keys(out).length > 0 ? out : null,
      bridgeInvalid: bridge.invalid,
      wordBridgeInvalid: wordBridge.invalid,
      baseLimitInvalid: baseLimit.invalid,
      maxLinesInvalid: maxLines.invalid,
      maxWordsInvalid: maxWords.invalid,
      invalidLabels
    };
  });

  const currentTimingOverrides = $derived(timingValidation.overrides);

  const activeOverrideCount = $derived(
    currentTimingOverrides ? Object.keys(currentTimingOverrides).length : 0
  );

  const activeModeDefaults = $derived(MODE_TIMING_DEFAULTS[activeMode]);

  const activeTimingPreset = $derived.by<
    'default' | 'reels' | 'youtube' | 'netflix' | 'raw' | null
  >(() => {
    const b = overrideBridgeMs.trim();
    const wb = overrideWordBridgeMs.trim();
    const bl = overrideBaseLimit.trim();
    const ml = overrideMaxLines.trim();
    const mw = overrideMaxWords.trim();
    if (!b && !wb && !bl && !ml && !mw) return 'default';
    if (b === '150' && wb === '80' && bl === '24' && ml === '1' && !mw) return 'reels';
    if (b === '100' && wb === '50' && bl === '75' && ml === '2' && !mw) return 'youtube';
    if (b === '80' && wb === '40' && bl === '84' && ml === '2' && !mw) return 'netflix';
    if (b === '0' && wb === '0' && !bl && ml === '0' && !mw) return 'raw';
    return null;
  });

  function timingPresetStyle(
    preset: 'default' | 'reels' | 'youtube' | 'netflix' | 'raw'
  ): string {
    return activeTimingPreset === preset
      ? 'background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);'
      : '';
  }

  $effect(() => {
    if (!initialized) {
      localMode = propMode ?? config.default_mode;
      localFormats = propFormats ? [...propFormats] : [...config.default_formats];
      localLanguage = propLanguage ?? 'tr';
      if (propTimingOverrides) {
        if (propTimingOverrides.bridge_ms !== undefined && propTimingOverrides.bridge_ms !== null) {
          overrideBridgeMs = String(propTimingOverrides.bridge_ms);
        }
        if (
          propTimingOverrides.word_bridge_ms !== undefined &&
          propTimingOverrides.word_bridge_ms !== null
        ) {
          overrideWordBridgeMs = String(propTimingOverrides.word_bridge_ms);
        }
        if (
          propTimingOverrides.base_limit !== undefined &&
          propTimingOverrides.base_limit !== null
        ) {
          overrideBaseLimit = String(propTimingOverrides.base_limit);
        }
        if (propTimingOverrides.max_lines !== undefined && propTimingOverrides.max_lines !== null) {
          overrideMaxLines = String(propTimingOverrides.max_lines);
        }
        if (propTimingOverrides.max_words !== undefined && propTimingOverrides.max_words !== null) {
          overrideMaxWords = String(propTimingOverrides.max_words);
        }
        if (Object.keys(propTimingOverrides).length > 0) {
          advancedTimingOpen = true;
        }
      }
      outputDir = config.output_dir_override ?? '';
      lastSyncedOutputDir = outputDir;
      initialized = true;
      return;
    }
    const cfgDir = config.output_dir_override ?? '';
    if (cfgDir !== lastSyncedOutputDir) {
      outputDir = cfgDir;
      lastSyncedOutputDir = cfgDir;
    }
  });

  $effect(() => {
    if (!initialized) return;
    onTimingOverridesChange?.(currentTimingOverrides);
  });

  const pipelineStages = ['decode', 'vad', 'asr_align', 'timing', 'export'] as const;

  function stageDisplayLabel(code: string): string {
    switch (code) {
      case 'decode':
        return i18n.t.transcribe.stageDecode;
      case 'vad':
        return i18n.t.transcribe.stageVad;
      case 'asr_align':
        return i18n.t.transcribe.stageAsrAlign;
      case 'timing':
        return i18n.t.transcribe.stageTiming;
      case 'export':
        return i18n.t.transcribe.stageExport;
      default:
        return code;
    }
  }

  function stageStateForItem(
    item: QueueItem,
    stageCode: (typeof pipelineStages)[number]
  ): 'done' | 'active' | 'pending' {
    if (item.status === 'completed') return 'done';
    if (item.stageCode === 'vocal_sep') {
      if (stageCode === 'decode' || stageCode === 'vad') return 'done';
      if (stageCode === 'asr_align' && item.status === 'running') return 'active';
      return 'pending';
    }
    const currentIdx = pipelineStages.indexOf(item.stageCode as (typeof pipelineStages)[number]);
    const targetIdx = pipelineStages.indexOf(stageCode);
    if (currentIdx === -1) return 'pending';
    if (targetIdx < currentIdx) return 'done';
    if (targetIdx === currentIdx && item.status === 'running') return 'active';
    return 'pending';
  }

  function stageStyle(item: QueueItem, stageCode: (typeof pipelineStages)[number]): string {
    const sState = stageStateForItem(item, stageCode);
    if (sState === 'done') {
      return 'background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);';
    }
    if (sState === 'active') {
      return 'background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);';
    }
    return 'background: var(--bg-surface); border-color: var(--border-subtle); color: var(--text-muted);';
  }

  const modeOrder: Array<{ id: ContentMode; icon: 'video' | 'film' | 'music' | 'mic' }> = [
    { id: 'video', icon: 'video' },
    { id: 'film', icon: 'film' },
    { id: 'music', icon: 'music' },
    { id: 'podcast', icon: 'mic' }
  ];

  const allFormats: OutputFormat[] = [
    'dmm_package',
    'sentence_srt',
    'word_srt',
    'plain_txt',
    'timed_txt',
    'vtt',
    'ass_karaoke',
    'lrc',
    'markdown',
    'docx',
    'odt'
  ];

  function toggleFormat(fmt: OutputFormat) {
    if (activeFormats.includes(fmt)) {
      setFormats(activeFormats.filter((f) => f !== fmt));
    } else {
      setFormats([...activeFormats, fmt]);
    }
  }

  function modeTitle(mode: ContentMode): string {
    return i18n.t.modes[mode].title;
  }

  function statusLabel(status: QueueItem['status']): string {
    switch (status) {
      case 'queued':
        return i18n.t.transcribe.statusQueued;
      case 'starting':
        return i18n.t.transcribe.statusStarting;
      case 'running':
        return i18n.t.transcribe.statusRunning;
      case 'completed':
        return i18n.t.transcribe.statusCompleted;
      case 'failed':
        return i18n.t.transcribe.statusFailed;
      case 'cancelled':
        return i18n.t.transcribe.statusCancelled;
    }
  }

  function hasDmmOutput(item: QueueItem): boolean {
    return item.outputFiles.some((f) => f.toLowerCase().endsWith('_veri_timing.json'));
  }

  function overrideCount(ov: TimingOverrides | null | undefined): number {
    return ov ? Object.keys(ov).length : 0;
  }

  function formatOverridesTooltip(ov: TimingOverrides): string {
    const lines = [i18n.t.tooltips.customTimingBadge];
    if (ov.bridge_ms !== undefined && ov.bridge_ms !== null) {
      lines.push(`${i18n.t.transcribe.overrideBridgeMs}: ${ov.bridge_ms}`);
    }
    if (ov.word_bridge_ms !== undefined && ov.word_bridge_ms !== null) {
      lines.push(`${i18n.t.transcribe.overrideWordBridgeMs}: ${ov.word_bridge_ms}`);
    }
    if (ov.base_limit !== undefined && ov.base_limit !== null) {
      lines.push(`${i18n.t.transcribe.overrideBaseLimit}: ${ov.base_limit}`);
    }
    if (ov.max_lines !== undefined && ov.max_lines !== null) {
      lines.push(`${i18n.t.transcribe.overrideMaxLines}: ${ov.max_lines}`);
    }
    if (ov.max_words !== undefined && ov.max_words !== null) {
      lines.push(`${i18n.t.transcribe.overrideMaxWords}: ${ov.max_words}`);
    }
    return lines.join('\n');
  }

  async function handleBrowseFiles() {
    const paths = await pickMediaFiles();
    if (paths.length > 0) {
      onEnqueue(
        paths,
        activeMode,
        activeFormats,
        activeLanguage,
        currentTimingOverrides,
        activeModel || null
      );
    }
  }

  function sanitizePastedPath(raw: string): string {
    let cleaned = raw.trim();
    if (
      cleaned.length >= 2 &&
      ((cleaned.startsWith('"') && cleaned.endsWith('"')) ||
        (cleaned.startsWith("'") && cleaned.endsWith("'")))
    ) {
      cleaned = cleaned.slice(1, -1).trim();
    }
    return cleaned;
  }

  let isCommittingOutputDir = false;

  async function commitOutputDir() {
    if (isCommittingOutputDir) return;
    const cleaned = sanitizePastedPath(outputDir);
    outputDir = cleaned;
    const nextOverride = cleaned.length > 0 ? cleaned : null;
    if ((config.output_dir_override ?? null) === nextOverride) return;
    isCommittingOutputDir = true;
    lastSyncedOutputDir = cleaned;
    try {
      await onUpdateConfig({ ...config, output_dir_override: nextOverride });
    } finally {
      isCommittingOutputDir = false;
    }
  }

  async function handlePickOutputDir() {
    const dir = await pickOutputDir();
    if (dir) {
      outputDir = dir;
      lastSyncedOutputDir = dir;
      await onUpdateConfig({ ...config, output_dir_override: dir });
    }
  }

  async function handleResetOutputDir() {
    outputDir = '';
    lastSyncedOutputDir = '';
    await onUpdateConfig({ ...config, output_dir_override: null });
  }

  async function handlePickGlossary() {
    const fileName = await onImportGlossary();
    if (fileName) {
      lastGlossaryFile = fileName;
    }
  }

  function handleHtmlDrop(ev: DragEvent) {
    ev.preventDefault();
    isHoveringDropzone = false;
    // In Tauri, getCurrentWebview().onDragDropEvent handles real paths without duplicates.
    if (isTauriRuntime()) return;
    const files = Array.from(ev.dataTransfer?.files ?? []);
    if (files.length === 0) return;
    const paths = files.map((f) => {
      const candidate = f as File & { path?: string };
      return candidate.path ?? f.name;
    });
    onEnqueue(
      paths,
      activeMode,
      activeFormats,
      activeLanguage,
      currentTimingOverrides,
      activeModel || null
    );
  }

  const hasCompletedItems = $derived(
    queue.some((q) => q.status === 'completed' || q.status === 'failed' || q.status === 'cancelled')
  );
  const queuedCount = $derived(queue.filter((q) => q.status === 'queued').length);

  function formatWarningsTooltip(item: QueueItem): string {
    const preview = item.warnings
      .slice(0, 5)
      .map((w) => `• ${w.code}: ${w.message}`);
    if (item.warnings.length > 5) {
      preview.push(`… +${item.warnings.length - 5}`);
    }
    return `${i18n.t.transcribe.warningsTooltipTitle}\n${preview.join('\n')}`;
  }

  function formatHistoryTimestamp(iso: string): string {
    return iso.slice(0, 16).replace('T', ' ');
  }
</script>

<div class="mx-auto flex max-w-5xl flex-col gap-6">
  <div>
    <h1 class="text-xl font-semibold tracking-tight">{i18n.t.transcribe.heading}</h1>
    <p class="mt-1 text-sm" style="color: var(--text-secondary);">
      {i18n.t.transcribe.subtitle}
    </p>
  </div>

  {#if needsStarterPack}
    <section
      class="flex flex-wrap items-center justify-between gap-3 rounded-xl border px-4 py-3"
      style="background: var(--warn-soft); border-color: var(--warn-border);"
    >
      <div class="flex min-w-0 items-start gap-3">
        <span class="mt-0.5 shrink-0" style="color: var(--warn);">
          <Icon name="layers" size={18} />
        </span>
        <div class="min-w-0">
          <div class="text-sm font-semibold" style="color: var(--text-primary);">
            {i18n.t.transcribe.starterPackBannerTitle}
          </div>
          <p class="mt-0.5 text-xs" style="color: var(--text-secondary);">
            {i18n.t.transcribe.starterPackBannerDesc}
          </p>
        </div>
      </div>
      {#if onGoToModels}
        <button
          type="button"
          class="btn-primary shrink-0 px-3.5 py-1.5 text-xs"
          onclick={onGoToModels}
        >
          {i18n.t.transcribe.starterPackBannerButton}
        </button>
      {/if}
    </section>
  {/if}

  <!-- 4 Content Modes -->
  <section class="flex flex-col gap-3">
    <h2 class="text-xs font-semibold tracking-wider uppercase" style="color: var(--text-muted);">
      {i18n.t.transcribe.modeSectionTitle}
    </h2>
    <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
      {#each modeOrder as item (item.id)}
        <button
          type="button"
          class="flex flex-col items-start gap-2 rounded-xl border p-4 text-left transition-colors"
          style="
            background: {activeMode === item.id ? 'var(--accent-soft)' : 'var(--bg-surface)'};
            border-color: {activeMode === item.id ? 'var(--accent-border)' : 'var(--border-subtle)'};
          "
          aria-pressed={activeMode === item.id}
          use:tooltip={i18n.t.tooltips.modes[item.id]}
          onclick={() => setMode(item.id)}
        >
          <div class="flex w-full items-center justify-between">
            <span
              class="flex h-8 w-8 items-center justify-center rounded-lg border"
              style="
                background: {activeMode === item.id ? 'var(--accent)' : 'var(--bg-surface-elevated)'};
                color: {activeMode === item.id ? 'var(--accent-ink)' : 'var(--accent)'};
                border-color: {activeMode === item.id ? 'transparent' : 'var(--border-subtle)'};
              "
            >
              <Icon name={item.icon} size={16} />
            </span>
            {#if activeMode === item.id}
              <span class="rounded-full p-1" style="color: var(--accent);">
                <Icon name="check" size={14} />
              </span>
            {/if}
          </div>
          <div class="text-sm font-semibold" style="color: var(--text-primary);">{i18n.t.modes[item.id].title}</div>
          <p class="text-xs leading-relaxed" style="color: var(--text-secondary);">{i18n.t.modes[item.id].desc}</p>
          <span
            class="mt-auto rounded px-1.5 py-0.5 text-[11px] font-mono-tabular"
            style="background: var(--bg-surface-elevated); color: var(--text-muted);"
          >
            {i18n.t.modes[item.id].meta}
          </span>
        </button>
      {/each}
    </div>
  </section>

  <!-- Dropzone & Output Formats -->
  <div class="grid grid-cols-1 gap-4 lg:grid-cols-12">
    <section
      class="surface-card flex flex-col justify-between gap-4 border-2 border-dashed p-5 lg:col-span-7"
      style="border-color: {isHoveringDropzone ? 'var(--accent)' : 'var(--border-strong)'};"
      ondragover={(ev) => {
        ev.preventDefault();
        isHoveringDropzone = true;
      }}
      ondragleave={() => (isHoveringDropzone = false)}
      ondrop={handleHtmlDrop}
      aria-label={i18n.t.transcribe.dropzoneTitle}
    >
      <div class="flex flex-col items-center py-4 text-center">
        <div
          class="mb-3 flex h-12 w-12 items-center justify-center rounded-2xl border"
          style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
        >
          <Icon name="upload" size={24} />
        </div>
        <h3 class="text-sm font-semibold">{i18n.t.transcribe.dropzoneTitle}</h3>
        <p class="mt-1 max-w-sm text-xs" style="color: var(--text-muted);">
          {i18n.t.transcribe.dropzoneHint}
        </p>
        <div class="mt-4 flex flex-wrap items-center justify-center gap-2">
          <button type="button" class="btn-primary px-4 py-2 text-xs" onclick={handleBrowseFiles}>
            {i18n.t.transcribe.pickFilesButton}
          </button>
          {#if showSampleButton}
            <button
              type="button"
              class="btn-secondary px-3 py-2 text-xs"
              onclick={() =>
                onEnqueue(
                  ['D:\\Videolar\\ornek_kayit.mp4'],
                  activeMode,
                  activeFormats,
                  activeLanguage,
                  currentTimingOverrides
                )}
            >
              {i18n.t.transcribe.addSampleButton}
            </button>
          {/if}
        </div>
      </div>

      <div class="flex flex-col gap-3 border-t pt-3" style="border-color: var(--border-subtle);">
        <div use:tooltip={i18n.t.tooltips.outputDir}>
          <label class="mb-1.5 block text-xs font-medium" style="color: var(--text-secondary);" for="out-dir-input">
            {i18n.t.transcribe.outputDirLabel}
          </label>
          <div class="flex gap-2">
            <input
              id="out-dir-input"
              type="text"
              class="input-field flex-1 px-3 py-1.5 text-xs font-mono-tabular"
              placeholder={i18n.t.transcribe.outputDirPlaceholder}
              bind:value={outputDir}
              onblur={() => void commitOutputDir()}
              onkeydown={(ev) => {
                if (ev.key === 'Enter') {
                  ev.preventDefault();
                  void commitOutputDir();
                  ev.currentTarget.blur();
                }
              }}
            />
            <button type="button" class="btn-secondary px-3 py-1.5 text-xs" onclick={handlePickOutputDir}>
              {i18n.t.transcribe.outputDirPick}
            </button>
            {#if outputDir}
              <button type="button" class="btn-secondary px-2.5 py-1.5 text-xs" onclick={handleResetOutputDir}>
                {i18n.t.transcribe.outputDirReset}
              </button>
            {/if}
          </div>
        </div>

        <div use:tooltip={i18n.t.tooltips.glossary}>
          <div class="mb-1.5 flex items-center justify-between gap-2">
            <label class="text-xs font-medium" style="color: var(--text-secondary);" for="glossary-file-input">
              {i18n.t.transcribe.glossaryLabel}
            </label>
            <span class="text-[11px] font-mono-tabular" style="color: var(--text-muted);">
              {config.glossary.length} {i18n.t.transcribe.glossaryCountSuffix}
            </span>
          </div>
          <div class="flex gap-2">
            <button
              id="glossary-file-input"
              type="button"
              class="input-field flex-1 cursor-pointer truncate px-3 py-1.5 text-left text-xs font-mono-tabular"
              style="color: {lastGlossaryFile ? 'var(--text-primary)' : 'var(--text-muted)'};"
              onclick={handlePickGlossary}
            >
              {lastGlossaryFile || i18n.t.transcribe.glossaryPlaceholder}
            </button>
            <button type="button" class="btn-secondary px-3 py-1.5 text-xs" onclick={handlePickGlossary}>
              {i18n.t.transcribe.glossaryPickButton}
            </button>
          </div>
        </div>
      </div>
    </section>

    <section class="surface-card flex flex-col gap-3 p-5 lg:col-span-5">
      <h2 class="text-xs font-semibold tracking-wider uppercase" style="color: var(--text-muted);">
        {i18n.t.transcribe.outputFormatsTitle}
      </h2>
      <div class="grid grid-cols-2 gap-2">
        {#each allFormats as fmt (fmt)}
          <label
            class="flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-2 text-xs transition-colors"
            style="
              background: {activeFormats.includes(fmt) ? 'var(--accent-soft)' : 'var(--bg-surface-elevated)'};
              border-color: {activeFormats.includes(fmt) ? 'var(--accent-border)' : 'var(--border-subtle)'};
              color: {activeFormats.includes(fmt) ? 'var(--text-primary)' : 'var(--text-secondary)'};
            "
            use:tooltip={i18n.t.tooltips.formats[fmt]}
          >
            <input
              type="checkbox"
              class="accent-amber-600"
              checked={activeFormats.includes(fmt)}
              onchange={() => toggleFormat(fmt)}
            />
            <span class="truncate font-medium">{i18n.t.formats[fmt]}</span>
          </label>
        {/each}
      </div>
      {#if activeFormats.length === 0}
        <div
          class="flex items-center gap-2 rounded-lg border px-3 py-2 text-xs"
          style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
          role="alert"
        >
          <Icon name="warn" size={14} class="shrink-0" />
          <span>{i18n.t.transcribe.needFormatWarning}</span>
        </div>
      {/if}
    </section>
  </div>

  <!-- Language & Collapsible Advanced Timing -->
  <section class="surface-card flex flex-col gap-3 p-4">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <div class="flex flex-wrap items-center gap-4">
        <div class="flex flex-wrap items-center gap-2.5">
          <label
            class="text-xs font-medium"
            style="color: var(--text-secondary);"
            for="asr-language-select"
            use:tooltip={i18n.t.tooltips.language}
          >
            {i18n.t.transcribe.languageLabel}
          </label>
          <select
            id="asr-language-select"
            class="input-field px-3 py-1.5 text-xs"
            value={activeLanguage}
            use:tooltip={i18n.t.tooltips.language}
            onchange={(ev) =>
              setLanguage((ev.currentTarget as HTMLSelectElement).value as TranscriptionLanguage)}
          >
            <option value="tr">{i18n.t.transcribe.languageTr}</option>
            <option value="en">{i18n.t.transcribe.languageEn}</option>
            <option value="auto">{i18n.t.transcribe.languageAuto}</option>
          </select>
        </div>

        <div class="flex flex-wrap items-center gap-2.5">
          <label
            class="text-xs font-medium"
            style="color: var(--text-secondary);"
            for="asr-model-select"
            use:tooltip={i18n.t.transcribe.tipModelSelect}
          >
            {i18n.t.transcribe.modelLabel}
          </label>
          <select
            id="asr-model-select"
            class="input-field px-3 py-1.5 text-xs"
            value={activeModel}
            use:tooltip={i18n.t.transcribe.tipModelSelect}
            onchange={(ev) => setModel((ev.currentTarget as HTMLSelectElement).value)}
          >
            <option value="">{i18n.t.transcribe.modelAutoOption}</option>
            <option value="qitv-asr-tr-parakeet">
              {`${i18n.t.transcribe.modelQitvOption}${modelOptionSuffix('qitv-asr-tr-parakeet')}`}
            </option>
            <option value="bitig-large-v1.0-q5_0">
              {`${i18n.t.transcribe.modelBitigOption}${modelOptionSuffix('bitig-large-v1.0-q5_0')}`}
            </option>
            <option value="nizarcan-parakeet-tr-en-0.6b">
              {`${i18n.t.transcribe.modelNizarcanOption}${modelOptionSuffix('nizarcan-parakeet-tr-en-0.6b')}`}
            </option>
          </select>
        </div>
      </div>

      <button
        type="button"
        class="btn-secondary flex items-center gap-2 px-3 py-1.5 text-xs"
        aria-expanded={advancedTimingOpen}
        aria-controls="advanced-timing-panel"
        use:tooltip={i18n.t.tooltips.advancedTiming}
        onclick={() => (advancedTimingOpen = !advancedTimingOpen)}
      >
        <span>{i18n.t.transcribe.advancedTimingToggle}</span>
        {#if activeOverrideCount > 0}
          <span
            class="rounded-full px-1.5 py-0.5 text-[10px] font-semibold font-mono-tabular"
            style="background: var(--accent-soft); color: var(--accent);"
          >
            {activeOverrideCount} {i18n.t.transcribe.advancedTimingActiveBadge}
          </span>
        {/if}
      </button>
    </div>

    {#if selectedModelMissing}
      <div
        class="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 text-xs"
        style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
      >
        <span class="flex items-center gap-1.5">
          <Icon name="warn" size={14} class="shrink-0" />
          <span>{i18n.t.transcribe.modelNotReadyWarning}</span>
        </span>
        {#if onGoToModels}
          <button
            type="button"
            class="btn-secondary px-2.5 py-1 text-[11px]"
            onclick={onGoToModels}
          >
            {i18n.t.transcribe.modelGoToModelsAction}
          </button>
        {/if}
      </div>
    {/if}

    {#if advancedTimingOpen}
      <div
        id="advanced-timing-panel"
        class="flex flex-col gap-3 border-t pt-3"
        style="border-color: var(--border-subtle);"
      >
        <p class="text-[11px]" style="color: var(--text-muted);">
          {i18n.t.transcribe.advancedTimingHint}
        </p>

        <div class="flex flex-wrap gap-2">
          <button
            type="button"
            class="btn-secondary px-2.5 py-1 text-[11px]"
            style={timingPresetStyle('default')}
            aria-pressed={activeTimingPreset === 'default'}
            use:tooltip={i18n.t.tooltips.presets.default}
            onclick={() => applyTimingPreset('default')}
          >
            {i18n.t.transcribe.presetDefault}
          </button>
          <button
            type="button"
            class="btn-secondary px-2.5 py-1 text-[11px]"
            style={timingPresetStyle('reels')}
            aria-pressed={activeTimingPreset === 'reels'}
            use:tooltip={i18n.t.tooltips.presets.reels}
            onclick={() => applyTimingPreset('reels')}
          >
            {i18n.t.transcribe.presetReels}
          </button>
          <button
            type="button"
            class="btn-secondary px-2.5 py-1 text-[11px]"
            style={timingPresetStyle('youtube')}
            aria-pressed={activeTimingPreset === 'youtube'}
            use:tooltip={i18n.t.tooltips.presets.youtube}
            onclick={() => applyTimingPreset('youtube')}
          >
            {i18n.t.transcribe.presetYoutube}
          </button>
          <button
            type="button"
            class="btn-secondary px-2.5 py-1 text-[11px]"
            style={timingPresetStyle('netflix')}
            aria-pressed={activeTimingPreset === 'netflix'}
            use:tooltip={i18n.t.tooltips.presets.netflix}
            onclick={() => applyTimingPreset('netflix')}
          >
            {i18n.t.transcribe.presetNetflix}
          </button>
          <button
            type="button"
            class="btn-secondary px-2.5 py-1 text-[11px]"
            style={timingPresetStyle('raw')}
            aria-pressed={activeTimingPreset === 'raw'}
            use:tooltip={i18n.t.tooltips.presets.raw}
            onclick={() => applyTimingPreset('raw')}
          >
            {i18n.t.transcribe.presetRaw}
          </button>
        </div>

        <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-5">
          <label
            class="flex flex-col gap-1 text-[11px]"
            style="color: var(--text-secondary);"
            use:tooltip={i18n.t.tooltips.overrides.bridgeMs}
          >
            <span>{i18n.t.transcribe.overrideBridgeMs}</span>
            <input
              type="number"
              min={TIMING_BOUNDS.bridgeMs.min}
              max={TIMING_BOUNDS.bridgeMs.max}
              step="10"
              class="input-field px-2.5 py-1.5 text-xs font-mono-tabular"
              style={timingValidation.bridgeInvalid ? 'border-color: var(--warn);' : ''}
              aria-invalid={timingValidation.bridgeInvalid || undefined}
              placeholder={activeModeDefaults.bridgeMs}
              value={overrideBridgeMs}
              oninput={(ev) => (overrideBridgeMs = (ev.currentTarget as HTMLInputElement).value)}
            />
          </label>

          <label
            class="flex flex-col gap-1 text-[11px]"
            style="color: var(--text-secondary);"
            use:tooltip={i18n.t.tooltips.overrides.wordBridgeMs}
          >
            <span>{i18n.t.transcribe.overrideWordBridgeMs}</span>
            <input
              type="number"
              min={TIMING_BOUNDS.wordBridgeMs.min}
              max={TIMING_BOUNDS.wordBridgeMs.max}
              step="10"
              class="input-field px-2.5 py-1.5 text-xs font-mono-tabular"
              style={timingValidation.wordBridgeInvalid ? 'border-color: var(--warn);' : ''}
              aria-invalid={timingValidation.wordBridgeInvalid || undefined}
              placeholder={activeModeDefaults.wordBridgeMs}
              value={overrideWordBridgeMs}
              oninput={(ev) => (overrideWordBridgeMs = (ev.currentTarget as HTMLInputElement).value)}
            />
          </label>

          <label
            class="flex flex-col gap-1 text-[11px]"
            style="color: var(--text-secondary);"
            use:tooltip={i18n.t.tooltips.overrides.baseLimit}
          >
            <span>{i18n.t.transcribe.overrideBaseLimit}</span>
            <input
              type="number"
              min={TIMING_BOUNDS.baseLimit.min}
              max={TIMING_BOUNDS.baseLimit.max}
              step="1"
              class="input-field px-2.5 py-1.5 text-xs font-mono-tabular"
              style={timingValidation.baseLimitInvalid ? 'border-color: var(--warn);' : ''}
              aria-invalid={timingValidation.baseLimitInvalid || undefined}
              placeholder={activeModeDefaults.baseLimit}
              value={overrideBaseLimit}
              oninput={(ev) => (overrideBaseLimit = (ev.currentTarget as HTMLInputElement).value)}
            />
          </label>

          <label
            class="flex flex-col gap-1 text-[11px]"
            style="color: var(--text-secondary);"
            use:tooltip={i18n.t.tooltips.overrides.maxLines}
          >
            <span>{i18n.t.transcribe.overrideMaxLines}</span>
            <input
              type="number"
              min={TIMING_BOUNDS.maxLines.min}
              max={TIMING_BOUNDS.maxLines.max}
              step="1"
              class="input-field px-2.5 py-1.5 text-xs font-mono-tabular"
              style={timingValidation.maxLinesInvalid ? 'border-color: var(--warn);' : ''}
              aria-invalid={timingValidation.maxLinesInvalid || undefined}
              placeholder={activeModeDefaults.maxLines}
              value={overrideMaxLines}
              oninput={(ev) => (overrideMaxLines = (ev.currentTarget as HTMLInputElement).value)}
            />
          </label>

          <label
            class="flex flex-col gap-1 text-[11px]"
            style="color: var(--text-secondary);"
            use:tooltip={i18n.t.tooltips.overrides.maxWords}
          >
            <span>{i18n.t.transcribe.overrideMaxWords}</span>
            <input
              type="number"
              min={TIMING_BOUNDS.maxWords.min}
              max={TIMING_BOUNDS.maxWords.max}
              step="1"
              class="input-field px-2.5 py-1.5 text-xs font-mono-tabular"
              style={timingValidation.maxWordsInvalid ? 'border-color: var(--warn);' : ''}
              aria-invalid={timingValidation.maxWordsInvalid || undefined}
              placeholder={i18n.t.transcribe.overridePlaceholderUnlimited}
              value={overrideMaxWords}
              oninput={(ev) => (overrideMaxWords = (ev.currentTarget as HTMLInputElement).value)}
            />
          </label>
        </div>

        {#if timingValidation.invalidLabels.length > 0}
          <div
            class="flex items-center gap-2 rounded-lg border px-3 py-2 text-[11px]"
            style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
            role="alert"
          >
            <Icon name="warn" size={14} class="shrink-0" />
            <span>
              {i18n.t.transcribe.timingRangeWarningPrefix} {timingValidation.invalidLabels.join(', ')}
            </span>
          </div>
        {/if}
      </div>
    {/if}
  </section>

  <!-- Session Queue -->
  <section class="surface-card p-5">
    <div class="mb-4 flex flex-wrap items-center justify-between gap-3">
      <div class="flex items-center gap-2.5">
        <h2
          class="text-sm font-semibold"
          use:tooltip={config.history_mode === 'session_ram_only'
            ? i18n.t.tooltips.queueRamBadge
            : i18n.t.tooltips.queueLocalBadge}
        >
          {i18n.t.transcribe.queueTitle}
        </h2>
        <span
          class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
          style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
          use:tooltip={config.history_mode === 'session_ram_only'
            ? i18n.t.tooltips.queueRamBadge
            : i18n.t.tooltips.queueLocalBadge}
        >
          {config.history_mode === 'session_ram_only'
            ? i18n.t.transcribe.ramSessionBadge
            : i18n.t.transcribe.localHistoryBadge}
        </span>
      </div>
      <div class="flex flex-wrap items-center gap-2">
        {#if queuedCount >= 2 || batchRunning}
          <button
            type="button"
            class="btn-primary flex items-center gap-1.5 px-3 py-1.5 text-xs"
            disabled={batchRunning}
            onclick={onStartAll}
          >
            <Icon name="play" size={13} />
            <span>
              {batchRunning
                ? i18n.t.transcribe.batchRunningLabel
                : `${i18n.t.transcribe.startAllButton} (${queuedCount})`}
            </span>
          </button>
        {/if}
        {#if hasCompletedItems}
          <button type="button" class="btn-secondary px-3 py-1.5 text-xs" onclick={onClearCompleted}>
            {i18n.t.transcribe.clearCompleted}
          </button>
        {/if}
      </div>
    </div>

    {#if queue.length === 0}
      <div
        class="rounded-lg border border-dashed py-8 text-center"
        style="border-color: var(--border-subtle);"
      >
        <p class="text-sm font-medium" style="color: var(--text-secondary);">
          {i18n.t.transcribe.emptyQueueTitle}
        </p>
        <p class="mt-1 text-xs" style="color: var(--text-muted);">
          {i18n.t.transcribe.emptyQueueHint}
        </p>
      </div>
    {:else}
      <div class="flex flex-col gap-2.5">
        {#each queue as item (item.id)}
          <div
            class="flex flex-col gap-2.5 rounded-lg border p-3.5"
            style="background: var(--bg-surface-elevated); border-color: var(--border-subtle);"
          >
            <div class="flex flex-wrap items-center justify-between gap-3">
              <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="truncate text-sm font-semibold">{item.fileName}</span>
                  <span
                    class="rounded px-1.5 py-0.5 text-[11px] font-medium"
                    style="background: var(--bg-surface); color: var(--text-secondary);"
                  >
                    {modeTitle(item.mode)}
                  </span>
                  <span
                    class="rounded border px-1.5 py-0.5 text-[10px] font-semibold font-mono-tabular"
                    style="background: var(--bg-surface); border-color: var(--border-subtle); color: var(--text-muted);"
                  >
                    {(item.language ?? 'tr').toUpperCase()}
                  </span>
                  {#if item.timingOverrides && overrideCount(item.timingOverrides) > 0}
                    <span
                      class="rounded border px-1.5 py-0.5 text-[10px] font-medium font-mono-tabular"
                      style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
                      use:tooltip={formatOverridesTooltip(item.timingOverrides)}
                    >
                      {overrideCount(item.timingOverrides)} {i18n.t.transcribe.advancedTimingActiveBadge}
                    </span>
                  {/if}
                </div>
                <div class="mt-1 flex flex-wrap items-center gap-3 text-xs" style="color: var(--text-muted);">
                  <span>{statusLabel(item.status)}</span>
                  {#if item.stage && item.stage !== statusLabel(item.status)}
                    <span class="font-mono-tabular">{item.stage}</span>
                  {/if}
                  {#if item.stageMessage && item.status === 'running'}
                    <span class="truncate font-mono-tabular text-[11px]">{item.stageMessage}</span>
                  {/if}
                  {#if item.warnings.length > 0}
                    <button
                      type="button"
                      class="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium transition-opacity hover:opacity-85"
                      style="background: var(--warn-soft); color: var(--warn);"
                      aria-expanded={expandedWarningsId === item.id}
                      use:tooltip={formatWarningsTooltip(item)}
                      onclick={() =>
                        (expandedWarningsId = expandedWarningsId === item.id ? null : item.id)}
                    >
                      <Icon name="warn" size={11} />
                      <span>{item.warnings.length} {i18n.t.transcribe.warningsLabel}</span>
                    </button>
                  {/if}
                  {#if item.status === 'completed'}
                    <span class="font-mono-tabular">{item.wordCount} {i18n.t.transcribe.statsWords}</span>
                    <span class="font-mono-tabular">{item.sentenceCount} {i18n.t.transcribe.statsSentences}</span>
                    <span class="font-mono-tabular">{(item.durationMs / 1000).toFixed(1)} {i18n.t.transcribe.statsDuration}</span>
                  {/if}
                </div>
              </div>

              <div class="flex shrink-0 items-center gap-2">
                {#if item.status === 'queued' || item.status === 'starting'}
                  <button
                    type="button"
                    class="btn-primary flex items-center gap-1.5 px-3 py-1.5 text-xs"
                    disabled={batchRunning || item.status !== 'queued'}
                    onclick={() => onStartItem(item.id)}
                  >
                    <Icon name="play" size={13} />
                    <span>
                      {item.status === 'starting'
                        ? i18n.t.transcribe.statusStarting
                        : i18n.t.transcribe.startButton}
                    </span>
                  </button>
                {:else if item.status === 'running'}
                  <button
                    type="button"
                    class="btn-danger flex items-center gap-1.5 px-3 py-1.5 text-xs"
                    disabled={item.cancelling}
                    onclick={() => onCancelItem(item.id)}
                  >
                    <Icon name="stop" size={13} />
                    <span>
                      {item.cancelling
                        ? i18n.t.transcribe.cancellingButton
                        : i18n.t.transcribe.cancelButton}
                    </span>
                  </button>
                {:else if item.status === 'failed' || item.status === 'cancelled'}
                  {#if onRetryItem}
                    <button
                      type="button"
                      class="btn-primary flex items-center gap-1.5 px-3 py-1.5 text-xs"
                      disabled={batchRunning}
                      use:tooltip={i18n.t.tooltips.retryItem}
                      onclick={() => onRetryItem(item.id)}
                    >
                      <Icon name="refresh" size={13} />
                      <span>{i18n.t.transcribe.retryButton}</span>
                    </button>
                  {/if}
                {:else if item.status === 'completed'}
                  <button
                    type="button"
                    class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
                    onclick={() => onOpenOutputFolder(item)}
                  >
                    <Icon name="folder" size={13} />
                    <span>{i18n.t.transcribe.openOutputFolderButton}</span>
                  </button>
                  <button
                    type="button"
                    class="btn-primary px-3 py-1.5 text-xs"
                    use:tooltip={hasDmmOutput(item)
                      ? i18n.t.tooltips.previewOpen
                      : i18n.t.tooltips.previewUnavailable}
                    onclick={() => onOpenPreview(item)}
                  >
                    {i18n.t.transcribe.openPreviewButton}
                  </button>
                {/if}
                <button
                  type="button"
                  class="rounded border p-1.5 transition-opacity disabled:cursor-not-allowed disabled:opacity-35"
                  style="border-color: var(--border-subtle); color: var(--text-muted);"
                  disabled={item.status === 'running' || item.status === 'starting'}
                  aria-label={i18n.t.transcribe.removeQueueItemAria}
                  use:tooltip={i18n.t.transcribe.removeQueueItemAria}
                  onclick={() => onRemoveItem(item.id)}
                >
                  <Icon name="x" size={14} />
                </button>
              </div>
            </div>

            {#if item.status === 'running' || item.status === 'completed'}
              <div class="flex flex-col gap-2">
                <div class="flex items-center gap-3">
                  <div class="h-1.5 flex-1 overflow-hidden rounded-full" style="background: var(--bg-input);">
                    <div
                      class="h-full rounded-full transition-all duration-200"
                      style="
                        width: {item.percent}%;
                        background: {item.status === 'completed' ? 'var(--ok)' : 'var(--accent)'};
                      "
                    ></div>
                  </div>
                  <span class="w-10 text-right text-xs font-mono-tabular" style="color: var(--text-muted);">
                    {item.percent}%
                  </span>
                </div>

                <div class="grid grid-cols-5 gap-1.5">
                  {#each pipelineStages as stageCode (stageCode)}
                    <div
                      class="truncate rounded border px-2 py-1 text-center text-[10px] font-medium"
                      style={stageStyle(item, stageCode)}
                    >
                      {stageDisplayLabel(stageCode)}
                    </div>
                  {/each}
                </div>
              </div>
            {/if}

            {#if expandedWarningsId === item.id && item.warnings.length > 0}
              <ul
                class="max-h-36 overflow-y-auto rounded-lg border px-3 py-2 text-[11px] font-mono-tabular"
                style="background: var(--bg-surface); border-color: var(--warn-border); color: var(--text-secondary);"
              >
                {#each item.warnings as warn, wIdx (`${warn.code}-${wIdx}`)}
                  <li class="py-0.5">
                    <span style="color: var(--warn);">{warn.code}</span>: {warn.message}
                  </li>
                {/each}
              </ul>
            {/if}

            {#if item.errorMessage}
              <p class="text-xs" style="color: var(--danger);">{item.errorMessage}</p>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <!-- Local Recent 20 History Mini List (Metadata Only) -->
  {#if config.history_mode === 'local_recent20'}
    <section class="surface-card p-5">
      <div class="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 class="text-sm font-semibold">{i18n.t.transcribe.recentHistoryTitle}</h2>
          <p class="mt-0.5 text-[11px]" style="color: var(--text-muted);">
            {i18n.t.transcribe.recentHistoryPrivacyNote}
          </p>
        </div>
        {#if recentHistory.length > 0}
          <button
            type="button"
            class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
            onclick={() => void onClearRecentHistory()}
          >
            <Icon name="trash" size={13} />
            <span>{i18n.t.transcribe.recentHistoryClearButton}</span>
          </button>
        {/if}
      </div>

      {#if recentHistory.length === 0}
        <p class="text-xs" style="color: var(--text-muted);">
          {i18n.t.transcribe.recentHistoryEmpty}
        </p>
      {:else}
        <ul class="flex flex-col gap-1.5">
          {#each recentHistory as entry (entry.id)}
            <li
              class="flex flex-wrap items-center justify-between gap-3 rounded-lg border px-3 py-2 text-xs"
              style="background: var(--bg-surface-elevated); border-color: var(--border-subtle);"
            >
              <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="truncate font-medium">{entry.file_name}</span>
                  <span
                    class="rounded px-1.5 py-0.5 text-[10px] font-medium"
                    style="background: var(--bg-surface); color: var(--text-secondary);"
                  >
                    {modeTitle(entry.mode)}
                  </span>
                  <span class="text-[11px]" style="color: var(--text-muted);">
                    {statusLabel(entry.status)}
                  </span>
                </div>
                <div class="mt-0.5 flex flex-wrap items-center gap-3 text-[11px] font-mono-tabular" style="color: var(--text-muted);">
                  <span>{formatHistoryTimestamp(entry.created_at_utc)}</span>
                  <span>{entry.word_count} {i18n.t.transcribe.statsWords}</span>
                  <span>{entry.duration_seconds.toFixed(1)} {i18n.t.transcribe.statsDuration}</span>
                </div>
              </div>
              {#if entry.output_dir}
                <button
                  type="button"
                  class="btn-secondary flex shrink-0 items-center gap-1.5 px-2.5 py-1 text-[11px]"
                  aria-label={i18n.t.transcribe.recentHistoryOpenFolderAria}
                  onclick={() => onOpenRecentFolder(entry)}
                >
                  <Icon name="folder" size={12} />
                  <span>{i18n.t.transcribe.openOutputFolderButton}</span>
                </button>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
</div>
