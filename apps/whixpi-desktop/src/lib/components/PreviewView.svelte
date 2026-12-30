<script lang="ts">
  import { onDestroy } from 'svelte';
  import { i18n } from '../i18n/index.svelte';
  import { tooltip } from '../tooltip';
  import {
    exportReeditDocument,
    extractFileName,
    formatTimecode,
    generateSampleDmmDocument,
    isTauriRuntime,
    loadDmmDocument,
    parentDirOfPath,
    pickDmmJsonFile,
    pickMediaFile,
    pickOutputDir,
    readPreviewAudio
  } from '../api';
  import type {
    DmmDocument,
    OutputFormat,
    TimingStatus,
    ToastItem,
    WordEdit,
    WordRecord
  } from '../types';
  import Icon from './Icon.svelte';

  interface Props {
    document: DmmDocument | null;
    outputFormats: OutputFormat[];
    outputDir: string;
    stem: string;
    sourcePath?: string | null;
    pendingEdits?: Record<number, string>;
    hasPendingReplacement?: boolean;
    onPendingEditsChange?: (next: Record<number, string>) => void;
    onConfirmReplacement?: () => void;
    onCancelReplacement?: () => void;
    onAddGlossaryTerm?: (wrong: string, correct: string) => Promise<void>;
    onDocumentChange: (
      doc: DmmDocument,
      nextDir?: string,
      nextStem?: string,
      nextSourcePath?: string | null
    ) => void;
    onToast: (message: string, tone: ToastItem['tone']) => void;
  }

  let {
    document,
    outputFormats,
    outputDir,
    stem,
    sourcePath = null,
    pendingEdits: propPendingEdits,
    hasPendingReplacement = false,
    onPendingEditsChange,
    onConfirmReplacement,
    onCancelReplacement,
    onAddGlossaryTerm,
    onDocumentChange,
    onToast
  }: Props = $props();

  const ex = $derived(i18n.t.extra);
  const showSampleButton = !isTauriRuntime();

  const ROW_HEIGHT = 44;
  const OVERSCAN = 10;
  const LOW_CONF_THRESHOLD = 0.5;
  const PLAYBACK_RATES = [0.75, 1, 1.25, 1.5] as const;

  let searchQuery = $state('');
  let findReplaceOpen = $state(false);
  let findQuery = $state('');
  let replaceValue = $state('');
  let addToGlossary = $state(false);
  let isReplacingAll = $state(false);
  let lowConfidenceOnly = $state(false);
  let timingFilter = $state<'all' | TimingStatus>('all');
  let localPendingEdits = $state<Record<number, string>>({});
  let editingWordId = $state<number | null>(null);
  let editingDraft = $state('');
  let selectedWordId = $state<number | null>(null);
  let isReexporting = $state(false);
  let pendingDiscardAction = $state<'open_file' | 'load_sample' | null>(null);

  const activePendingEdits = $derived(propPendingEdits ?? localPendingEdits);

  function setPendingEdits(next: Record<number, string>) {
    if (onPendingEditsChange) {
      onPendingEditsChange(next);
    } else {
      localPendingEdits = next;
    }
  }

  // Click-to-listen audio preview state
  let audioEl = $state<HTMLAudioElement | null>(null);
  let audioObjectUrl = $state<string | null>(null);
  let audioFileName = $state<string>('');
  let audioTruncated = $state(false);
  let audioPreviewDurationSecs = $state<number | null>(null);
  let audioLoading = $state(false);
  let audioError = $state<string>('');
  let isPlaying = $state(false);
  let currentTime = $state(0);
  let audioDuration = $state(0);
  let playbackRate = $state<number>(1);
  let audioLoadToken = 0;

  let viewportEl = $state<HTMLDivElement | null>(null);
  let scrollTop = $state(0);
  let viewportHeight = $state(480);
  let prevDocumentRef: DmmDocument | null = null;
  let prevSourcePath: string | null = null;
  let skipNextAudioReset = false;

  function revokeAudioUrl() {
    if (audioEl) {
      audioEl.pause();
      audioEl.removeAttribute('src');
      audioEl.load();
    }
    if (audioObjectUrl) {
      URL.revokeObjectURL(audioObjectUrl);
      audioObjectUrl = null;
    }
    audioFileName = '';
    audioTruncated = false;
    audioPreviewDurationSecs = null;
    audioError = '';
    isPlaying = false;
    currentTime = 0;
    audioDuration = 0;
  }

  function decodeBase64ToBlob(base64: string, mime: string): Blob {
    const binary = atob(base64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new Blob([bytes], { type: mime || 'audio/wav' });
  }

  function extractRawError(err: unknown): string {
    if (typeof err === 'string') return err;
    if (err instanceof Error) return err.message;
    return '';
  }

  async function loadAudioFromPath(path: string, announce = true) {
    const token = ++audioLoadToken;
    audioLoading = true;
    audioError = '';
    try {
      const dto = await readPreviewAudio(path);
      if (token !== audioLoadToken) return;
      const blob = decodeBase64ToBlob(dto.base64_data, dto.mime);
      const nextUrl = URL.createObjectURL(blob);
      revokeAudioUrl();
      audioObjectUrl = nextUrl;
      audioFileName = dto.file_name || extractFileName(path);
      audioTruncated = dto.truncated === true;
      audioPreviewDurationSecs =
        typeof dto.duration_secs === 'number' && Number.isFinite(dto.duration_secs)
          ? dto.duration_secs
          : null;
      if (announce) {
        onToast(ex.preview.audioLoadedToast, 'ok');
      }
    } catch (err) {
      if (token !== audioLoadToken) return;
      const raw = extractRawError(err);
      if (raw.includes('AUDIO_PREVIEW_TOO_LARGE')) {
        audioError = ex.preview.audioTooLarge;
        onToast(ex.preview.audioTooLarge, 'warn');
      } else if (raw.includes('AUDIO_PATH_REJECTED')) {
        audioError = ex.preview.audioPathRejected;
        onToast(ex.preview.audioPathRejected, 'error');
      } else {
        audioError = raw ? `${ex.preview.audioLoadError} (${raw})` : ex.preview.audioLoadError;
        onToast(audioError, 'error');
      }
    } finally {
      if (token === audioLoadToken) {
        audioLoading = false;
      }
    }
  }

  async function handlePickAudio() {
    const path = await pickMediaFile();
    if (!path) return;
    await loadAudioFromPath(path, true);
  }

  function handleClearAudio() {
    audioLoadToken++;
    audioLoading = false;
    revokeAudioUrl();
  }

  onDestroy(() => {
    audioLoadToken++;
    revokeAudioUrl();
  });

  $effect(() => {
    const nextDoc = document;
    const nextSource = sourcePath ?? null;
    if (nextDoc !== prevDocumentRef) {
      const isInitialMount = prevDocumentRef === null;
      prevDocumentRef = nextDoc;
      if (!isInitialMount && !onPendingEditsChange) {
        localPendingEdits = {};
      }
      editingWordId = null;
      editingDraft = '';
      selectedWordId = null;
      pendingDiscardAction = null;
      if (skipNextAudioReset) {
        skipNextAudioReset = false;
      } else if (nextSource !== prevSourcePath && nextSource) {
        prevSourcePath = nextSource;
        void loadAudioFromPath(nextSource, false);
      } else if (!nextSource) {
        prevSourcePath = null;
        audioLoadToken++;
        audioLoading = false;
        revokeAudioUrl();
      }
    } else if (nextSource !== prevSourcePath) {
      prevSourcePath = nextSource;
      if (nextSource) {
        void loadAudioFromPath(nextSource, false);
      } else {
        audioLoadToken++;
        audioLoading = false;
        revokeAudioUrl();
      }
    }
  });

  $effect(() => {
    if (audioEl) {
      audioEl.playbackRate = playbackRate;
    }
  });

  function focusSelect(node: HTMLInputElement) {
    queueMicrotask(() => {
      node.focus();
      node.select();
    });
    return {};
  }

  function timingStatusLabel(status: TimingStatus): string {
    switch (status) {
      case 'timed':
        return i18n.t.preview.statusTimed;
      case 'missing_start':
        return i18n.t.preview.statusMissingStart;
      case 'missing_end':
        return i18n.t.preview.statusMissingEnd;
      case 'missing_both':
        return i18n.t.preview.statusMissingBoth;
      case 'invalid_timing':
        return i18n.t.preview.statusInvalidTiming;
    }
  }

  function formatLabel(fmt: OutputFormat): string {
    return i18n.t.formats[fmt];
  }

  function displayWord(row: WordRecord): string {
    return activePendingEdits[row.id] ?? row.word;
  }

  const docLocale = $derived.by(() => {
    const lang = (document?.source.language || document?.processing.language || 'tr')
      .trim()
      .toLocaleLowerCase('en-US');
    return lang.startsWith('tr') ? 'tr-TR' : 'en-US';
  });

  const effectiveFormats = $derived<OutputFormat[]>(
    outputFormats.length > 0 ? outputFormats : ['dmm_package', 'sentence_srt', 'word_srt']
  );

  const activeFormatsSummary = $derived.by(() => {
    const names = effectiveFormats.map(formatLabel);
    if (names.length <= 2) return names.join(', ');
    return `${names.slice(0, 2).join(', ')} +${names.length - 2}`;
  });

  const activeFormatsTooltip = $derived(
    `${ex.preview.tipActiveFormats}\n${effectiveFormats.map(formatLabel).join(' · ')}`
  );

  const filteredWords = $derived.by(() => {
    const words = document?.words ?? [];
    const locale = docLocale;
    const q = searchQuery.trim().toLocaleLowerCase(locale);
    return words.filter((w) => {
      if (
        lowConfidenceOnly &&
        (w.alignment_score === null || w.alignment_score >= LOW_CONF_THRESHOLD)
      ) {
        return false;
      }
      if (timingFilter !== 'all' && w.timing_status !== timingFilter) {
        return false;
      }
      if (q) {
        const text = (activePendingEdits[w.id] ?? w.word).toLocaleLowerCase(locale);
        if (!text.includes(q)) return false;
      }
      return true;
    });
  });

  const activeWordId = $derived.by(() => {
    if (!audioObjectUrl || !document) return null;
    const t = currentTime;
    const words = document.words;
    for (let i = 0; i < words.length; i++) {
      const w = words[i];
      if (w.start !== null && w.end !== null && t >= w.start && t <= w.end) {
        return w.id;
      }
    }
    return null;
  });

  $effect(() => {
    const activeId = activeWordId;
    if (!isPlaying || activeId === null || editingWordId !== null || !viewportEl) return;
    const idx = filteredWords.findIndex((w) => w.id === activeId);
    if (idx < 0) return;
    const rowTop = idx * ROW_HEIGHT;
    const rowBottom = rowTop + ROW_HEIGHT;
    if (rowTop < viewportEl.scrollTop || rowBottom > viewportEl.scrollTop + viewportHeight) {
      viewportEl.scrollTop = Math.max(0, rowTop - viewportHeight * 0.35);
    }
  });

  const inlineHasWhitespace = $derived(
    editingWordId !== null && /\s/.test(editingDraft.trim())
  );

  const totalHeight = $derived(filteredWords.length * ROW_HEIGHT);
  const startIndex = $derived(Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN));
  const endIndex = $derived(
    Math.min(filteredWords.length, Math.ceil((scrollTop + viewportHeight) / ROW_HEIGHT) + OVERSCAN)
  );
  const visibleRows = $derived(filteredWords.slice(startIndex, endIndex));
  const offsetY = $derived(startIndex * ROW_HEIGHT);

  const editCount = $derived(Object.keys(activePendingEdits).length);
  const findTrimmed = $derived(findQuery.trim());
  const replaceTrimmed = $derived(replaceValue.trim());
  const findHasWhitespace = $derived(findTrimmed.length > 0 && /\s/.test(findTrimmed));
  const replaceHasWhitespace = $derived(replaceTrimmed.length > 0 && /\s/.test(replaceTrimmed));
  const findReplaceInvalid = $derived(findHasWhitespace || replaceHasWhitespace);

  const findMatchIds = $derived.by(() => {
    if (!document || !findTrimmed || findHasWhitespace) return [];
    const locale = docLocale;
    const targetNorm = findTrimmed.toLocaleLowerCase(locale);
    const ids: number[] = [];
    for (const w of document.words) {
      const currentText = (activePendingEdits[w.id] ?? w.word).toLocaleLowerCase(locale);
      if (currentText === targetNorm) {
        ids.push(w.id);
      }
    }
    return ids;
  });

  const canReplaceAll = $derived(
    !isReplacingAll &&
      findTrimmed.length > 0 &&
      replaceTrimmed.length > 0 &&
      !findReplaceInvalid &&
      findMatchIds.length > 0
  );

  async function handleReplaceAll() {
    if (!document || !canReplaceAll) return;
    isReplacingAll = true;
    try {
      const matchSet = new Set(findMatchIds);
      const nextEdits = { ...activePendingEdits };
      let changedCount = 0;
      for (const w of document.words) {
        if (!matchSet.has(w.id)) continue;
        const currentText = nextEdits[w.id] ?? w.word;
        if (currentText === replaceTrimmed) continue;
        changedCount++;
        if (replaceTrimmed === w.word) {
          delete nextEdits[w.id];
        } else {
          nextEdits[w.id] = replaceTrimmed;
        }
      }
      setPendingEdits(nextEdits);
      if (changedCount > 0) {
        onToast(`${changedCount} ${ex.preview.replaceDoneSuffix}`, 'ok');
      } else {
        onToast(ex.preview.replaceNoChangeToast, 'info');
      }
      if (addToGlossary && onAddGlossaryTerm) {
        await onAddGlossaryTerm(findTrimmed, replaceTrimmed);
      }
    } finally {
      isReplacingAll = false;
    }
  }

  const lowConfCount = $derived(
    (document?.words ?? []).filter(
      (w) => w.alignment_score !== null && w.alignment_score < LOW_CONF_THRESHOLD
    ).length
  );

  function startInlineEdit(row: WordRecord) {
    selectedWordId = row.id;
    editingWordId = row.id;
    editingDraft = displayWord(row);
  }

  function applyInlineDraftToMap(
    row: WordRecord,
    base: Record<number, string>
  ): { ok: boolean; next: Record<number, string> } {
    const trimmed = editingDraft.trim();
    if (!trimmed) {
      return { ok: true, next: base };
    }
    if (/\s/.test(trimmed)) {
      return { ok: false, next: base };
    }
    if (trimmed !== row.word) {
      return { ok: true, next: { ...base, [row.id]: trimmed } };
    }
    if (row.id in base) {
      const next = { ...base };
      delete next[row.id];
      return { ok: true, next };
    }
    return { ok: true, next: base };
  }

  function commitInlineEdit(row: WordRecord): boolean {
    const result = applyInlineDraftToMap(row, activePendingEdits);
    if (!result.ok) return false;
    if (result.next !== activePendingEdits) {
      setPendingEdits(result.next);
    }
    editingWordId = null;
    return true;
  }

  function cancelInlineEdit() {
    editingWordId = null;
  }

  function togglePlayPause() {
    if (!audioEl || !audioObjectUrl) return;
    if (audioEl.paused) {
      void audioEl.play().catch(() => {
        audioError = ex.preview.audioPlaybackError;
      });
    } else {
      audioEl.pause();
    }
  }

  function seekRelative(deltaSeconds: number) {
    if (!audioEl || !audioObjectUrl) return;
    const maxTime = Number.isFinite(audioDuration) && audioDuration > 0 ? audioDuration : Infinity;
    const target = Math.max(0, Math.min(maxTime, audioEl.currentTime + deltaSeconds));
    audioEl.currentTime = target;
    currentTime = target;
  }

  function seekToWordAndPlay(row: WordRecord) {
    selectedWordId = row.id;
    if (!audioEl || !audioObjectUrl || row.start === null) return;
    audioEl.currentTime = Math.max(0, row.start);
    currentTime = audioEl.currentTime;
    audioEl.playbackRate = playbackRate;
    void audioEl.play().catch(() => {
      audioError = ex.preview.audioPlaybackError;
    });
  }

  function handleWindowKeydown(ev: KeyboardEvent) {
    if (!document || editingWordId !== null) return;
    const target = ev.target as HTMLElement | null;
    if (target) {
      const tag = target.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable) {
        return;
      }
      if (ev.key === ' ' && (tag === 'BUTTON' || tag === 'A')) {
        return;
      }
    }
    if (ev.key === ' ' && audioObjectUrl) {
      ev.preventDefault();
      togglePlayPause();
    } else if (ev.key === 'ArrowLeft' && audioObjectUrl) {
      ev.preventDefault();
      seekRelative(-2);
    } else if (ev.key === 'ArrowRight' && audioObjectUrl) {
      ev.preventDefault();
      seekRelative(2);
    } else if (ev.key === 'Enter' && selectedWordId !== null) {
      if (target && (target.tagName === 'BUTTON' || target.tagName === 'A')) return;
      const found = filteredWords.find((w) => w.id === selectedWordId);
      if (found) {
        ev.preventDefault();
        startInlineEdit(found);
      }
    }
  }

  async function performOpenFile() {
    const path = await pickDmmJsonFile();
    if (!path) return;
    try {
      const doc = await loadDmmDocument(path);
      const fname = extractFileName(path);
      const nextStem = fname
        .replace(/_veri_timing\.json$/i, '')
        .replace(/_veri\.json$/i, '')
        .replace(/\.json$/i, '');
      const nextDir = parentDirOfPath(path) || outputDir;
      setPendingEdits({});
      pendingDiscardAction = null;
      editingWordId = null;
      editingDraft = '';
      selectedWordId = null;
      scrollTop = 0;
      if (viewportEl) viewportEl.scrollTop = 0;
      onDocumentChange(doc, nextDir, nextStem, null);
      onToast(i18n.t.preview.docLoadedToast, 'ok');
    } catch (err) {
      const detail = extractRawError(err);
      onToast(detail ? `${i18n.t.errors.invalidPath} (${detail})` : i18n.t.errors.invalidPath, 'error');
    }
  }

  async function handleOpenFile() {
    if (editCount > 0) {
      pendingDiscardAction = 'open_file';
      return;
    }
    await performOpenFile();
  }

  function performLoadSample() {
    const doc = generateSampleDmmDocument(10_500);
    setPendingEdits({});
    pendingDiscardAction = null;
    editingWordId = null;
    editingDraft = '';
    selectedWordId = null;
    scrollTop = 0;
    if (viewportEl) viewportEl.scrollTop = 0;
    onDocumentChange(doc, outputDir, 'ornek_uzun_video', null);
    onToast(i18n.t.preview.docLoadedToast, 'ok');
  }

  function handleLoadSample() {
    if (editCount > 0) {
      pendingDiscardAction = 'load_sample';
      return;
    }
    performLoadSample();
  }

  async function handleConfirmUnsavedDiscard() {
    if (hasPendingReplacement) {
      pendingDiscardAction = null;
      editingWordId = null;
      editingDraft = '';
      selectedWordId = null;
      scrollTop = 0;
      if (viewportEl) viewportEl.scrollTop = 0;
      onConfirmReplacement?.();
      return;
    }
    const action = pendingDiscardAction;
    pendingDiscardAction = null;
    if (action === 'open_file') {
      await performOpenFile();
    } else if (action === 'load_sample') {
      performLoadSample();
    }
  }

  function handleCancelUnsavedDiscard() {
    pendingDiscardAction = null;
    if (hasPendingReplacement) {
      onCancelReplacement?.();
    }
  }

  async function handleReexport() {
    if (!document || isReexporting) return;

    let editsMap = activePendingEdits;
    if (editingWordId !== null) {
      const activeRow = document.words.find((w) => w.id === editingWordId);
      if (activeRow) {
        const flushed = applyInlineDraftToMap(activeRow, editsMap);
        if (!flushed.ok) {
          onToast(ex.preview.singleWordError, 'warn');
          return;
        }
        editsMap = flushed.next;
        if (editsMap !== activePendingEdits) {
          setPendingEdits(editsMap);
        }
      }
      editingWordId = null;
      editingDraft = '';
    }

    let targetDir = outputDir.trim();
    if (isTauriRuntime() && !targetDir) {
      const picked = await pickOutputDir();
      if (!picked) {
        onToast(i18n.t.preview.selectOutputDirPrompt, 'info');
        return;
      }
      targetDir = picked;
    }
    const effectiveStem =
      stem.trim() ||
      document.source.file_name.replace(/\.[^.]+$/, '').trim() ||
      'whixpi_export';
    const edits: WordEdit[] = Object.entries(editsMap).map(([idStr, newWord]) => ({
      word_id: Number(idStr),
      new_word: newWord
    }));
    isReexporting = true;
    try {
      const res = await exportReeditDocument(
        document,
        edits,
        effectiveFormats,
        targetDir,
        effectiveStem
      );
      skipNextAudioReset = true;
      setPendingEdits({});
      pendingDiscardAction = null;
      onDocumentChange(res.document, targetDir || undefined, effectiveStem);
      editingWordId = null;
      editingDraft = '';
      onToast(i18n.t.preview.reexportSuccess, 'ok');
    } catch (err) {
      const raw = extractRawError(err);
      onToast(raw ? `${i18n.t.preview.reexportError} (${raw})` : i18n.t.preview.reexportError, 'error');
    } finally {
      isReexporting = false;
    }
  }

  $effect(() => {
    if (!viewportEl) return;
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        viewportHeight = entry.contentRect.height || 480;
      }
    });
    observer.observe(viewportEl);
    return () => observer.disconnect();
  });
</script>

<svelte:window onkeydown={handleWindowKeydown} />

<div class="mx-auto flex h-full max-w-6xl flex-col gap-3.5">
  <div class="flex flex-wrap items-end justify-between gap-3">
    <div>
      <h1 class="text-xl font-semibold tracking-tight">{i18n.t.preview.heading}</h1>
      <p class="mt-1 text-sm" style="color: var(--text-secondary);">
        {i18n.t.preview.subtitle}
      </p>
    </div>
    <div class="flex flex-wrap items-center gap-2">
      {#if document}
        <button
          type="button"
          class="btn-secondary flex items-center gap-1.5 px-3 py-2 text-xs"
          use:tooltip={ex.preview.tipLoadAudio}
          onclick={() => void handlePickAudio()}
        >
          <Icon name="audio" size={14} />
          <span>{ex.preview.loadAudioButton}</span>
        </button>
      {/if}
      <button
        type="button"
        class="btn-secondary px-3 py-2 text-xs"
        use:tooltip={ex.preview.tipLoadFile}
        onclick={handleOpenFile}
      >
        {i18n.t.preview.loadFileButton}
      </button>
      {#if showSampleButton}
        <button
          type="button"
          class="btn-secondary px-3 py-2 text-xs"
          use:tooltip={ex.preview.tipLoadSample}
          onclick={handleLoadSample}
        >
          {i18n.t.preview.loadSample10kButton}
        </button>
      {/if}
    </div>
  </div>

  {#if pendingDiscardAction !== null || hasPendingReplacement}
    <div
      class="flex flex-wrap items-center justify-between gap-3 rounded-xl border px-4 py-2.5 text-xs"
      style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
      role="alert"
    >
      <div class="flex items-center gap-2">
        <Icon name="warn" size={14} class="shrink-0" />
        <span class="font-medium">{ex.preview.unsavedOpenWarning}</span>
      </div>
      <div class="flex flex-wrap items-center gap-2">
        <button
          type="button"
          class="btn-secondary px-2.5 py-1 text-[11px]"
          onclick={handleCancelUnsavedDiscard}
        >
          {ex.preview.unsavedOpenCancelButton}
        </button>
        <button
          type="button"
          class="btn-danger px-3 py-1 text-[11px]"
          onclick={() => void handleConfirmUnsavedDiscard()}
        >
          {ex.preview.unsavedOpenConfirmButton}
        </button>
      </div>
    </div>
  {/if}

  {#if !document}
    <div class="surface-card flex flex-1 flex-col items-center justify-center p-12 text-center">
      <div
        class="mb-4 flex h-12 w-12 items-center justify-center rounded-2xl border"
        style="background: var(--bg-surface-elevated); border-color: var(--border-subtle); color: var(--accent);"
      >
        <Icon name="captions" size={24} />
      </div>
      <h2 class="text-base font-semibold">{i18n.t.preview.emptyTitle}</h2>
      <p class="mt-1.5 max-w-md text-xs leading-relaxed" style="color: var(--text-muted);">
        {i18n.t.preview.emptyHint}
      </p>
      <div class="mt-5 flex flex-wrap items-center justify-center gap-2">
        <button
          type="button"
          class="btn-primary px-4 py-2 text-xs"
          use:tooltip={ex.preview.tipLoadFile}
          onclick={handleOpenFile}
        >
          {i18n.t.preview.loadFileButton}
        </button>
        {#if showSampleButton}
          <button
            type="button"
            class="btn-secondary px-4 py-2 text-xs"
            use:tooltip={ex.preview.tipLoadSample}
            onclick={handleLoadSample}
          >
            {i18n.t.preview.loadSample10kButton}
          </button>
        {/if}
      </div>
    </div>
  {:else}
    <!-- Click-to-Listen Audio Player Bar -->
    <div class="surface-card flex flex-col gap-2 px-3.5 py-2.5">
      {#if audioObjectUrl}
        <audio
          bind:this={audioEl}
          src={audioObjectUrl}
          preload="metadata"
          class="hidden"
          onloadedmetadata={() => {
            if (audioEl && Number.isFinite(audioEl.duration)) {
              audioDuration = audioEl.duration;
              audioEl.playbackRate = playbackRate;
            }
          }}
          ontimeupdate={() => {
            if (audioEl) currentTime = audioEl.currentTime;
          }}
          onplay={() => (isPlaying = true)}
          onpause={() => (isPlaying = false)}
          onended={() => (isPlaying = false)}
          onerror={() => {
            isPlaying = false;
            audioError = ex.preview.audioPlaybackError;
          }}
        ></audio>

        <div class="flex flex-wrap items-center gap-2.5">
          <button
            type="button"
            class="btn-primary flex h-8 w-8 shrink-0 items-center justify-center rounded-lg p-0"
            aria-label={isPlaying ? ex.preview.audioPauseAria : ex.preview.audioPlayAria}
            use:tooltip={ex.preview.tipAudioPlayPause}
            onclick={togglePlayPause}
          >
            {#if isPlaying}
              <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <rect x="6" y="4" width="4" height="16" rx="1" />
                <rect x="14" y="4" width="4" height="16" rx="1" />
              </svg>
            {:else}
              <Icon name="play" size={14} />
            {/if}
          </button>

          <button
            type="button"
            class="btn-secondary px-2 py-1 text-[11px] font-mono-tabular"
            aria-label={ex.preview.audioSeekBackAria}
            use:tooltip={ex.preview.tipAudioSeekBack}
            onclick={() => seekRelative(-2)}
          >
            {'-2s'}
          </button>

          <button
            type="button"
            class="btn-secondary px-2 py-1 text-[11px] font-mono-tabular"
            aria-label={ex.preview.audioSeekFwdAria}
            use:tooltip={ex.preview.tipAudioSeekFwd}
            onclick={() => seekRelative(2)}
          >
            {'+2s'}
          </button>

          <span class="min-w-[68px] text-[11px] font-mono-tabular" style="color: var(--text-secondary);">
            {formatTimecode(currentTime)}
          </span>

          <input
            type="range"
            class="min-w-[140px] flex-1 accent-amber-600"
            min="0"
            max={audioDuration > 0 ? audioDuration : 1}
            step="0.01"
            value={Math.min(currentTime, audioDuration > 0 ? audioDuration : 1)}
            aria-label={ex.preview.audioScrubAria}
            oninput={(ev) => {
              const next = Number((ev.currentTarget as HTMLInputElement).value);
              currentTime = next;
              if (audioEl) audioEl.currentTime = next;
            }}
          />

          <span class="min-w-[68px] text-right text-[11px] font-mono-tabular" style="color: var(--text-muted);">
            {formatTimecode(audioDuration > 0 ? audioDuration : audioPreviewDurationSecs)}
          </span>

          <div
            class="flex items-center gap-0.5 rounded-lg border p-0.5"
            style="background: var(--bg-surface-elevated); border-color: var(--border-subtle);"
            use:tooltip={ex.preview.tipAudioSpeed}
          >
            {#each PLAYBACK_RATES as rate (rate)}
              <button
                type="button"
                class="rounded px-1.5 py-0.5 text-[10px] font-semibold font-mono-tabular"
                style="
                  background: {playbackRate === rate ? 'var(--accent)' : 'transparent'};
                  color: {playbackRate === rate ? 'var(--accent-ink)' : 'var(--text-secondary)'};
                "
                aria-pressed={playbackRate === rate}
                onclick={() => (playbackRate = rate)}
              >
                {`${rate}×`}
              </button>
            {/each}
          </div>

          <span
            class="max-w-[180px] truncate rounded border px-2 py-0.5 text-[11px] font-mono-tabular"
            style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
          >
            {audioFileName || ex.preview.audioReadyLabel}
          </span>

          {#if audioTruncated}
            <span
              class="shrink-0 rounded border px-2 py-0.5 text-[11px] font-medium"
              style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
              use:tooltip={ex.preview.tipAudioTruncated}
            >
              {ex.preview.audioTruncatedBadge}
            </span>
          {/if}

          <button
            type="button"
            class="rounded p-1 opacity-70 hover:opacity-100"
            style="color: var(--text-muted);"
            aria-label={ex.preview.audioCloseAria}
            use:tooltip={ex.preview.tipAudioClose}
            onclick={handleClearAudio}
          >
            <Icon name="x" size={14} />
          </button>
        </div>

        <div class="text-[11px]" style="color: var(--text-muted);">
          {ex.preview.audioShortcutsHint}
        </div>
      {:else}
        <div class="flex flex-wrap items-center justify-between gap-2 text-xs" style="color: var(--text-secondary);">
          <div class="flex items-center gap-2">
            <span style="color: var(--accent);"><Icon name="audio" size={15} /></span>
            <span>{audioLoading ? ex.preview.audioLoading : ex.preview.audioNoFile}</span>
          </div>
          <span class="text-[11px]" style="color: var(--text-muted);">
            {ex.preview.audioShortcutsHint}
          </span>
        </div>
      {/if}

      {#if audioError}
        <div
          class="flex items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs"
          style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
        >
          <Icon name="warn" size={14} class="shrink-0" />
          <span>{audioError}</span>
        </div>
      {/if}
    </div>

    <!-- Filter & Re-export Bar -->
    <div class="surface-card flex flex-col gap-3 p-3.5">
      <div class="flex flex-wrap items-center justify-between gap-3">
        <div class="flex flex-wrap items-center gap-2.5">
          <div class="relative flex items-center" use:tooltip={ex.preview.tipSearch}>
            <span class="pointer-events-none absolute left-2.5" style="color: var(--text-muted);">
              <Icon name="search" size={14} />
            </span>
            <input
              type="search"
              class="input-field w-52 py-1.5 pr-3 pl-8 text-xs"
              placeholder={i18n.t.preview.searchPlaceholder}
              bind:value={searchQuery}
              oninput={() => {
                scrollTop = 0;
                if (viewportEl) viewportEl.scrollTop = 0;
              }}
            />
          </div>

          <button
            type="button"
            class="btn-secondary flex items-center gap-1.5 px-2.5 py-1.5 text-xs"
            style={findReplaceOpen
              ? 'background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);'
              : ''}
            aria-expanded={findReplaceOpen}
            aria-controls="find-replace-bar"
            use:tooltip={ex.preview.tipFindReplaceToggle}
            onclick={() => (findReplaceOpen = !findReplaceOpen)}
          >
            <Icon name="edit" size={13} />
            <span>{ex.preview.findReplaceToggle}</span>
          </button>

          <label
            class="flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs"
            style="
              background: {lowConfidenceOnly ? 'var(--warn-soft)' : 'var(--bg-surface-elevated)'};
              border-color: {lowConfidenceOnly ? 'var(--warn-border)' : 'var(--border-subtle)'};
            "
            use:tooltip={ex.preview.tipLowConfidence}
          >
            <input
              type="checkbox"
              class="accent-amber-600"
              bind:checked={lowConfidenceOnly}
              onchange={() => {
                scrollTop = 0;
                if (viewportEl) viewportEl.scrollTop = 0;
              }}
            />
            <span>{i18n.t.preview.lowConfidenceToggle}</span>
          </label>

          <select
            class="input-field px-2.5 py-1.5 text-xs"
            aria-label={i18n.t.preview.colStatus}
            use:tooltip={ex.preview.tipTimingFilter}
            bind:value={timingFilter}
            onchange={() => {
              scrollTop = 0;
              if (viewportEl) viewportEl.scrollTop = 0;
            }}
          >
            <option value="all">{i18n.t.preview.allTimingStatus}</option>
            <option value="timed">{i18n.t.preview.statusTimed}</option>
            <option value="missing_start">{i18n.t.preview.statusMissingStart}</option>
            <option value="missing_end">{i18n.t.preview.statusMissingEnd}</option>
            <option value="missing_both">{i18n.t.preview.statusMissingBoth}</option>
            <option value="invalid_timing">{i18n.t.preview.statusInvalidTiming}</option>
          </select>
        </div>

        <div class="flex flex-wrap items-center gap-2">
          {#if editCount > 0}
            <span
              class="rounded-full border px-2.5 py-1 text-xs font-medium font-mono-tabular"
              style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
            >
              {editCount} {i18n.t.preview.dirtyBadge}
            </span>
            <button
              type="button"
              class="btn-secondary px-2.5 py-1.5 text-xs"
              use:tooltip={ex.preview.tipDiscardEdits}
              onclick={() => {
                setPendingEdits({});
                pendingDiscardAction = null;
              }}
            >
              {i18n.t.preview.discardEditsButton}
            </button>
          {/if}
          <span
            class="rounded-full border px-2.5 py-1 text-[11px] font-medium"
            style="background: var(--bg-surface-elevated); border-color: var(--border-subtle); color: var(--text-secondary);"
            use:tooltip={activeFormatsTooltip}
          >
            {`${ex.preview.activeFormatsPrefix} (${effectiveFormats.length}): ${activeFormatsSummary}`}
          </span>
          <button
            type="button"
            class="btn-primary flex items-center gap-1.5 px-3.5 py-1.5 text-xs"
            disabled={isReexporting}
            use:tooltip={ex.preview.tipReexport}
            onclick={handleReexport}
          >
            <Icon name="download" size={14} />
            <span>{isReexporting ? ex.preview.reexportingLabel : i18n.t.preview.reexportButton}</span>
          </button>
        </div>
      </div>

      {#if findReplaceOpen}
        <div
          id="find-replace-bar"
          class="flex flex-col gap-2 border-t pt-3"
          style="border-color: var(--border-subtle);"
        >
          <div class="flex flex-wrap items-center gap-2">
            <input
              type="text"
              class="input-field w-44 px-2.5 py-1.5 text-xs"
              style={findHasWhitespace ? 'border-color: var(--danger);' : ''}
              aria-label={ex.preview.findInputAria}
              aria-invalid={findHasWhitespace || undefined}
              placeholder={ex.preview.findPlaceholder}
              use:tooltip={ex.preview.tipFindInput}
              bind:value={findQuery}
              onkeydown={(ev) => {
                if (ev.key === 'Escape') findReplaceOpen = false;
                if (ev.key === 'Enter' && canReplaceAll) void handleReplaceAll();
              }}
            />
            <span class="text-xs" style="color: var(--text-muted);" aria-hidden="true">{'→'}</span>
            <input
              type="text"
              class="input-field w-44 px-2.5 py-1.5 text-xs"
              style={replaceHasWhitespace ? 'border-color: var(--danger);' : ''}
              aria-label={ex.preview.replaceInputAria}
              aria-invalid={replaceHasWhitespace || undefined}
              placeholder={ex.preview.replacePlaceholder}
              use:tooltip={ex.preview.tipReplaceInput}
              bind:value={replaceValue}
              onkeydown={(ev) => {
                if (ev.key === 'Escape') findReplaceOpen = false;
                if (ev.key === 'Enter' && canReplaceAll) void handleReplaceAll();
              }}
            />

            {#if findTrimmed && !findHasWhitespace}
              <span
                class="rounded-full border px-2.5 py-1 text-[11px] font-medium font-mono-tabular"
                style="
                  background: {findMatchIds.length > 0 ? 'var(--accent-soft)' : 'var(--bg-surface-elevated)'};
                  border-color: {findMatchIds.length > 0 ? 'var(--accent-border)' : 'var(--border-subtle)'};
                  color: {findMatchIds.length > 0 ? 'var(--accent)' : 'var(--text-muted)'};
                "
              >
                {findMatchIds.length > 0
                  ? `${findMatchIds.length} ${ex.preview.findMatchesSuffix}`
                  : ex.preview.findNoMatch}
              </span>
            {/if}

            {#if onAddGlossaryTerm}
              <label
                class="flex cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs"
                style="
                  background: {addToGlossary ? 'var(--ok-soft)' : 'var(--bg-surface-elevated)'};
                  border-color: {addToGlossary ? 'var(--ok-border)' : 'var(--border-subtle)'};
                  color: {addToGlossary ? 'var(--ok)' : 'var(--text-secondary)'};
                "
                use:tooltip={ex.preview.tipAddToGlossary}
              >
                <input type="checkbox" class="accent-amber-600" bind:checked={addToGlossary} />
                <span>{ex.preview.addToGlossaryLabel}</span>
              </label>
            {/if}

            <button
              type="button"
              class="btn-primary px-3 py-1.5 text-xs"
              disabled={!canReplaceAll}
              use:tooltip={ex.preview.tipReplaceAll}
              onclick={() => void handleReplaceAll()}
            >
              {ex.preview.replaceAllButton}
            </button>
          </div>

          {#if findReplaceInvalid}
            <div class="text-[11px] font-medium" style="color: var(--danger);" role="alert">
              {ex.preview.findReplaceSingleWordError}
            </div>
          {/if}
        </div>
      {/if}
    </div>

    <!-- Stats Row -->
    <div class="flex flex-wrap items-center gap-4 px-1 text-xs font-mono-tabular" style="color: var(--text-muted);">
      <span>{i18n.t.preview.statsTotal}: <strong style="color: var(--text-primary);">{document.words.length}</strong></span>
      <span>{i18n.t.preview.statsShown}: <strong style="color: var(--text-primary);">{filteredWords.length}</strong></span>
      <span>{i18n.t.preview.statsTimed}: <strong style="color: var(--ok);">{document.validation.timed_words}</strong></span>
      <span>{i18n.t.preview.statsUntimed}: <strong style="color: var(--danger);">{document.validation.untimed_words + document.validation.invalid_timing_words}</strong></span>
      <span>{i18n.t.preview.statsLowConf}: <strong style="color: var(--warn);">{lowConfCount}</strong></span>
    </div>

    <!-- Virtualized 10,000+ Word Grid (ZERO {@html}) -->
    <div
      class="surface-card flex min-h-0 flex-1 flex-col overflow-hidden"
      role="grid"
      aria-label={ex.preview.gridAriaLabel}
      aria-rowcount={filteredWords.length}
    >
      <div role="rowgroup" class="shrink-0">
        <div
          role="row"
          class="grid grid-cols-[64px_1fr_112px_112px_72px_132px_112px] items-center border-b px-3 py-2 text-[11px] font-semibold uppercase tracking-wider"
          style="background: var(--bg-surface-elevated); border-color: var(--border-subtle); color: var(--text-muted);"
        >
          <span role="columnheader">{i18n.t.preview.colId}</span>
          <span role="columnheader">{i18n.t.preview.colWord}</span>
          <span role="columnheader">{i18n.t.preview.colStart}</span>
          <span role="columnheader">{i18n.t.preview.colEnd}</span>
          <span role="columnheader">{i18n.t.preview.colScore}</span>
          <span role="columnheader">{i18n.t.preview.colStatus}</span>
          <span role="columnheader" class="text-right">{i18n.t.preview.colAction}</span>
        </div>
      </div>

      {#if filteredWords.length === 0}
        <div class="flex flex-1 items-center justify-center p-10 text-sm" style="color: var(--text-muted);">
          {i18n.t.preview.noMatches}
        </div>
      {:else}
        <div
          bind:this={viewportEl}
          role="rowgroup"
          class="min-h-0 flex-1 overflow-y-auto"
          onscroll={(ev) => (scrollTop = (ev.currentTarget as HTMLDivElement).scrollTop)}
        >
          <div style="height: {totalHeight}px; position: relative;">
            <div style="transform: translateY({offsetY}px); position: absolute; inset: 0 0 auto 0;">
              {#each visibleRows as row, idx (row.id)}
                {@const isActivePlaying = activeWordId === row.id}
                {@const isSelected = selectedWordId === row.id}
                <div
                  class="grid cursor-pointer grid-cols-[64px_1fr_112px_112px_72px_132px_112px] items-center border-b px-3 text-xs transition-colors"
                  style="
                    height: {ROW_HEIGHT}px;
                    border-color: var(--border-subtle);
                    box-shadow: {isActivePlaying ? 'inset 3px 0 0 var(--accent)' : isSelected ? 'inset 2px 0 0 var(--border-strong)' : 'none'};
                    background: {isActivePlaying
                      ? 'var(--accent-soft)'
                      : row.id in activePendingEdits
                        ? 'var(--accent-soft)'
                        : row.timing_status !== 'timed'
                          ? 'var(--danger-soft)'
                          : isSelected
                            ? 'var(--bg-surface-elevated)'
                            : 'transparent'};
                  "
                  role="row"
                  aria-rowindex={startIndex + idx + 1}
                  aria-selected={isSelected}
                  tabindex="0"
                  onclick={(ev) => {
                    const el = ev.target as HTMLElement | null;
                    if (editingWordId === row.id || el?.closest('button, input')) return;
                    seekToWordAndPlay(row);
                  }}
                  ondblclick={(ev) => {
                    const el = ev.target as HTMLElement | null;
                    if (el?.closest('button, input')) return;
                    startInlineEdit(row);
                  }}
                  onkeydown={(ev) => {
                    const el = ev.target as HTMLElement | null;
                    if (el?.closest('button, input, textarea, select')) return;
                    if (ev.key === 'Enter' && editingWordId !== row.id) {
                      ev.stopPropagation();
                      startInlineEdit(row);
                    }
                  }}
                >
                  <span role="gridcell" class="font-mono-tabular" style="color: var(--text-muted);">
                    {row.id}
                  </span>

                  <div role="gridcell" class="flex min-w-0 flex-col justify-center pr-3">
                    {#if editingWordId === row.id}
                      <div class="flex flex-col gap-0.5">
                        <input
                          type="text"
                          class="input-field w-full max-w-xs px-2 py-0.5 text-xs"
                          style={inlineHasWhitespace ? 'border-color: var(--danger);' : ''}
                          aria-invalid={inlineHasWhitespace}
                          bind:value={editingDraft}
                          use:focusSelect
                          onkeydown={(ev) => {
                            ev.stopPropagation();
                            if (ev.key === 'Enter' && !inlineHasWhitespace) commitInlineEdit(row);
                            if (ev.key === 'Escape') cancelInlineEdit();
                          }}
                        />
                        {#if inlineHasWhitespace}
                          <span class="truncate text-[10px] font-medium" style="color: var(--danger);">
                            {ex.preview.singleWordError}
                          </span>
                        {/if}
                      </div>
                    {:else}
                      <div class="flex min-w-0 items-center gap-2">
                        <span class="truncate font-medium" style="color: var(--text-primary);">
                          {displayWord(row)}
                        </span>
                        {#if row.id in activePendingEdits}
                          <span
                            class="shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold"
                            style="background: var(--accent); color: var(--accent-ink);"
                          >
                            {i18n.t.preview.editedMarker}
                          </span>
                        {/if}
                      </div>
                    {/if}
                  </div>

                  <span role="gridcell" class="font-mono-tabular" style="color: var(--text-secondary);">
                    {formatTimecode(row.start)}
                  </span>
                  <span role="gridcell" class="font-mono-tabular" style="color: var(--text-secondary);">
                    {formatTimecode(row.end)}
                  </span>
                  <span
                    role="gridcell"
                    class="font-mono-tabular font-medium"
                    style="color: {row.alignment_score !== null && row.alignment_score < LOW_CONF_THRESHOLD ? 'var(--warn)' : 'var(--text-secondary)'};"
                  >
                    {row.alignment_score !== null ? row.alignment_score.toFixed(2) : '—'}
                  </span>
                  <span role="gridcell">
                    <span
                      class="rounded-full border px-2 py-0.5 text-[10px] font-medium"
                      style="
                        background: {row.timing_status !== 'timed' ? 'var(--danger-soft)' : 'var(--ok-soft)'};
                        border-color: {row.timing_status !== 'timed' ? 'var(--danger-border)' : 'var(--ok-border)'};
                        color: {row.timing_status !== 'timed' ? 'var(--danger)' : 'var(--ok)'};
                      "
                    >
                      {timingStatusLabel(row.timing_status)}
                    </span>
                  </span>

                  <div role="gridcell" class="flex items-center justify-end gap-1">
                    {#if editingWordId === row.id}
                      <button
                        type="button"
                        class="btn-primary px-2 py-1 text-[10px]"
                        disabled={inlineHasWhitespace}
                        use:tooltip={ex.preview.tipSaveInline}
                        onclick={() => commitInlineEdit(row)}
                      >
                        {i18n.t.preview.saveInline}
                      </button>
                      <button
                        type="button"
                        class="btn-secondary px-1.5 py-1 text-[10px]"
                        use:tooltip={ex.preview.tipCancelInline}
                        onclick={cancelInlineEdit}
                      >
                        {i18n.t.preview.cancelInline}
                      </button>
                    {:else}
                      {#if audioObjectUrl && row.start !== null}
                        <button
                          type="button"
                          class="btn-secondary flex items-center justify-center p-1"
                          aria-label={ex.preview.audioRowPlayAria}
                          use:tooltip={ex.preview.tipRowPlay}
                          onclick={() => seekToWordAndPlay(row)}
                        >
                          <Icon name="play" size={11} />
                        </button>
                      {/if}
                      <button
                        type="button"
                        class="btn-secondary flex items-center gap-1 px-2 py-1 text-[10px]"
                        use:tooltip={ex.preview.tipEditRow}
                        onclick={() => startInlineEdit(row)}
                      >
                        <Icon name="edit" size={11} />
                        <span>{i18n.t.preview.editButton}</span>
                      </button>
                    {/if}
                  </div>
                </div>
              {/each}
            </div>
          </div>
        </div>
      {/if}
    </div>
  {/if}
</div>
