<script lang="ts">
  import { i18n } from '../i18n/index.svelte';
  import { tooltip } from '../tooltip';
  import {
    checkForUpdates,
    getDiagnosticBundle,
    localizeUpdateNote,
    openSafeExternalUrl,
    purgeLogs,
    triggerTextDownload
  } from '../api';
  import type {
    AppConfig,
    HistoryMode,
    LogLevel,
    ToastItem,
    UiLanguage,
    UiTheme,
    UpdateCheckDto
  } from '../types';
  import Icon from './Icon.svelte';

  const REPO_BLOB_BASE = 'https://github.com/orcnt/WHIXPI/blob/main';

  interface Props {
    config: AppConfig;
    recentHistoryCount: number;
    onSaveConfig: (next: AppConfig) => Promise<void>;
    onResetConfig: () => Promise<void>;
    onClearRecentHistory: () => Promise<void>;
    onToast: (message: string, tone: ToastItem['tone']) => void;
  }

  let {
    config,
    recentHistoryCount,
    onSaveConfig,
    onResetConfig,
    onClearRecentHistory,
    onToast
  }: Props = $props();

  const ex = $derived(i18n.t.extra);

  let draft = $state<AppConfig>({
    config_version: 1,
    ui_language: 'tr',
    ui_theme: 'dark',
    default_mode: 'video',
    default_formats: ['dmm_package', 'sentence_srt', 'word_srt', 'plain_txt'],
    output_dir_override: null,
    models_dir: null,
    log_level: 'normal',
    history_mode: 'session_ram_only',
    check_updates_on_start: false,
    enable_diarization: false,
    glossary: [],
    hf_endpoint_override: null
  });
  let syncedRef: AppConfig | null = null;

  let wrongWord = $state('');
  let correctWord = $state('');
  let caseSensitive = $state(false);
  let wholeWord = $state(true);

  let diagOpen = $state(false);
  let diagLines = $state<string[]>([]);
  let lastDiagTriggerEl: HTMLElement | null = null;
  let updateResult = $state<UpdateCheckDto | null>(null);
  let isSaving = $state(false);
  let confirmResetOpen = $state(false);
  let isResetting = $state(false);

  const aboutLinks = $derived([
    { label: ex.settings.aboutLicenseLabel, url: `${REPO_BLOB_BASE}/LICENSE` },
    { label: ex.settings.aboutPrivacyLabel, url: `${REPO_BLOB_BASE}/PRIVACY.md` },
    { label: ex.settings.aboutDisclaimerLabel, url: `${REPO_BLOB_BASE}/DISCLAIMER.md` },
    { label: ex.settings.aboutNoticesLabel, url: `${REPO_BLOB_BASE}/THIRD_PARTY_NOTICES.md` }
  ]);

  function cloneConfig(src: AppConfig): AppConfig {
    return {
      ...src,
      default_formats: [...src.default_formats],
      glossary: src.glossary.map((g) => ({ ...g }))
    };
  }

  function configsEqualIgnoringTopbar(a: AppConfig, b: AppConfig): boolean {
    if (
      a.default_mode !== b.default_mode ||
      (a.default_model ?? null) !== (b.default_model ?? null) ||
      a.output_dir_override !== b.output_dir_override ||
      a.models_dir !== b.models_dir ||
      a.log_level !== b.log_level ||
      a.history_mode !== b.history_mode ||
      a.check_updates_on_start !== b.check_updates_on_start ||
      a.enable_diarization !== b.enable_diarization ||
      a.hf_endpoint_override !== b.hf_endpoint_override ||
      a.default_formats.length !== b.default_formats.length ||
      a.glossary.length !== b.glossary.length
    ) {
      return false;
    }
    if (a.default_formats.some((f, idx) => f !== b.default_formats[idx])) {
      return false;
    }
    return !a.glossary.some((g, idx) => {
      const orig = b.glossary[idx];
      return (
        g.wrong !== orig.wrong ||
        g.correct !== orig.correct ||
        g.case_sensitive !== orig.case_sensitive ||
        g.whole_word !== orig.whole_word
      );
    });
  }

  $effect(() => {
    if (syncedRef !== config) {
      if (
        syncedRef !== null &&
        configsEqualIgnoringTopbar(syncedRef, config) &&
        (syncedRef.ui_language !== config.ui_language || syncedRef.ui_theme !== config.ui_theme)
      ) {
        // Topbar language/theme quick-toggle changed config while user may have unsaved edits:
        // preserve draft fields and sync only the toggled topbar property.
        draft = {
          ...draft,
          ui_language:
            syncedRef.ui_language !== config.ui_language ? config.ui_language : draft.ui_language,
          ui_theme: syncedRef.ui_theme !== config.ui_theme ? config.ui_theme : draft.ui_theme
        };
      } else {
        draft = cloneConfig(config);
      }
      syncedRef = config;
    }
  });

  const isDirty = $derived.by(() => {
    if (
      draft.ui_language !== config.ui_language ||
      draft.ui_theme !== config.ui_theme ||
      draft.default_mode !== config.default_mode ||
      draft.output_dir_override !== config.output_dir_override ||
      draft.models_dir !== config.models_dir ||
      draft.log_level !== config.log_level ||
      draft.history_mode !== config.history_mode ||
      draft.check_updates_on_start !== config.check_updates_on_start ||
      draft.enable_diarization !== config.enable_diarization ||
      draft.hf_endpoint_override !== config.hf_endpoint_override ||
      draft.default_formats.length !== config.default_formats.length ||
      draft.glossary.length !== config.glossary.length
    ) {
      return true;
    }
    if (draft.default_formats.some((f, idx) => f !== config.default_formats[idx])) {
      return true;
    }
    return draft.glossary.some((g, idx) => {
      const orig = config.glossary[idx];
      return (
        g.wrong !== orig.wrong ||
        g.correct !== orig.correct ||
        g.case_sensitive !== orig.case_sensitive ||
        g.whole_word !== orig.whole_word
      );
    });
  });

  function discardChanges() {
    draft = cloneConfig(config);
    wrongWord = '';
    correctWord = '';
  }

  async function handleConfirmReset() {
    isResetting = true;
    try {
      syncedRef = null;
      await onResetConfig();
      confirmResetOpen = false;
    } finally {
      isResetting = false;
    }
  }

  function addGlossaryEntry() {
    const w = wrongWord.trim();
    const c = correctWord.trim();
    if (!w || !c) return;
    const norm = w.toLocaleLowerCase('tr-TR');
    const duplicate = draft.glossary.some((g) => g.wrong.trim().toLocaleLowerCase('tr-TR') === norm);
    if (duplicate) {
      onToast(ex.settings.glossaryDuplicateToast, 'warn');
      return;
    }
    draft = {
      ...draft,
      glossary: [
        ...draft.glossary,
        { wrong: w, correct: c, case_sensitive: caseSensitive, whole_word: wholeWord }
      ]
    };
    wrongWord = '';
    correctWord = '';
  }

  function removeGlossaryEntry(index: number) {
    draft = {
      ...draft,
      glossary: draft.glossary.filter((_, idx) => idx !== index)
    };
  }

  async function handleSave() {
    isSaving = true;
    try {
      await onSaveConfig(draft);
    } catch (err) {
      const raw = typeof err === 'string' ? err : err instanceof Error ? err.message : '';
      onToast(raw ? `${i18n.t.errors.generic} (${raw})` : i18n.t.errors.generic, 'error');
    } finally {
      isSaving = false;
    }
  }

  async function handlePurgeLogs() {
    try {
      const deleted = await purgeLogs();
      onToast(`${i18n.t.settings.logsPurgedToast} (${deleted})`, 'ok');
    } catch {
      onToast(i18n.t.errors.generic, 'error');
    }
  }

  async function handleOpenDiagnostic(triggerEl?: HTMLElement | null) {
    lastDiagTriggerEl = triggerEl ?? (document.activeElement as HTMLElement | null);
    try {
      const raw = await getDiagnosticBundle();
      diagLines = raw.split(/\r?\n/);
      diagOpen = true;
    } catch {
      onToast(i18n.t.errors.generic, 'error');
    }
  }

  function closeDiagModal() {
    diagOpen = false;
    const prev = lastDiagTriggerEl;
    lastDiagTriggerEl = null;
    if (prev && prev.isConnected) {
      queueMicrotask(() => prev.focus());
    }
  }

  function modalTrap(node: HTMLElement) {
    const getFocusable = () =>
      Array.from(
        node.querySelectorAll<HTMLElement>(
          'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
        )
      ).filter((el) => el.offsetParent !== null);

    queueMicrotask(() => {
      const items = getFocusable();
      (items[0] ?? node).focus();
    });

    const onKeydown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        closeDiagModal();
        return;
      }
      if (ev.key !== 'Tab') return;
      const items = getFocusable();
      if (items.length === 0) return;
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement as HTMLElement | null;
      if (ev.shiftKey) {
        if (!active || active === first || !node.contains(active)) {
          ev.preventDefault();
          last.focus();
        }
      } else if (!active || active === last || !node.contains(active)) {
        ev.preventDefault();
        first.focus();
      }
    };

    node.addEventListener('keydown', onKeydown);
    return {
      destroy() {
        node.removeEventListener('keydown', onKeydown);
      }
    };
  }

  async function handleCopyDiag() {
    try {
      await navigator.clipboard.writeText(diagLines.join('\n'));
      onToast(i18n.t.mcp.copiedToast, 'ok');
    } catch {
      onToast(i18n.t.errors.generic, 'error');
    }
  }

  function handleDownloadDiag() {
    triggerTextDownload('whixpi-diagnostic-clean.txt', diagLines.join('\n'));
    onToast(i18n.t.settings.diagDownloadedToast, 'ok');
  }

  async function handleCheckUpdates() {
    try {
      updateResult = await checkForUpdates();
    } catch {
      onToast(i18n.t.errors.generic, 'error');
    }
  }
</script>

<div class="mx-auto flex max-w-5xl flex-col gap-5">
  <div>
    <h1 class="text-xl font-semibold tracking-tight">{i18n.t.settings.heading}</h1>
    <p class="mt-1 text-sm" style="color: var(--text-secondary);">
      {i18n.t.settings.subtitle}
    </p>
  </div>

  {#if isDirty}
    <div
      class="flex flex-wrap items-center justify-between gap-2 rounded-xl border px-4 py-2.5 text-xs"
      style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
      role="status"
    >
      <div class="flex items-center gap-2">
        <Icon name="warn" size={14} class="shrink-0" />
        <span class="font-medium">{ex.settings.unsavedBanner}</span>
      </div>
      <button
        type="button"
        class="btn-secondary px-2.5 py-1 text-[11px]"
        use:tooltip={ex.settings.tipDiscardConfig}
        onclick={discardChanges}
      >
        {ex.settings.discardButton}
      </button>
    </div>
  {/if}

  <!-- Appearance & Language + History Policy -->
  <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
    <section class="surface-card flex flex-col gap-4 p-5">
      <h2 class="text-sm font-semibold">{i18n.t.settings.appearanceTitle}</h2>
      <div class="flex flex-col gap-2">
        <label class="text-xs font-medium" style="color: var(--text-secondary);" for="lang-select">
          {i18n.t.settings.languageLabel}
        </label>
        <select
          id="lang-select"
          class="input-field px-3 py-2 text-xs"
          use:tooltip={ex.settings.tipLanguage}
          value={draft.ui_language}
          onchange={(ev) => {
            const val = (ev.currentTarget as HTMLSelectElement).value as UiLanguage;
            draft = { ...draft, ui_language: val };
          }}
        >
          <option value="tr">{i18n.t.app.langTr}</option>
          <option value="en">{i18n.t.app.langEn}</option>
        </select>
      </div>
      <div class="flex flex-col gap-2">
        <label class="text-xs font-medium" style="color: var(--text-secondary);" for="theme-select">
          {i18n.t.settings.themeLabel}
        </label>
        <select
          id="theme-select"
          class="input-field px-3 py-2 text-xs"
          use:tooltip={ex.settings.tipTheme}
          value={draft.ui_theme}
          onchange={(ev) => {
            const val = (ev.currentTarget as HTMLSelectElement).value as UiTheme;
            draft = { ...draft, ui_theme: val };
          }}
        >
          <option value="dark">{i18n.t.app.themeDark}</option>
          <option value="light">{i18n.t.app.themeLight}</option>
          <option value="system">{i18n.t.app.themeSystem}</option>
        </select>
      </div>
    </section>

    <section class="surface-card flex flex-col gap-3 p-5">
      <h2 class="text-sm font-semibold">{i18n.t.settings.historyTitle}</h2>
      <label
        class="surface-elevated flex cursor-pointer items-start gap-2.5 p-3"
        use:tooltip={ex.settings.tipHistoryRam}
      >
        <input
          type="radio"
          name="history-mode"
          class="mt-0.5 accent-amber-600"
          checked={draft.history_mode === 'session_ram_only'}
          onchange={() => (draft = { ...draft, history_mode: 'session_ram_only' as HistoryMode })}
        />
        <div>
          <div class="text-xs font-semibold">{i18n.t.settings.historyRamLabel}</div>
          <div class="mt-0.5 text-[11px]" style="color: var(--text-secondary);">
            {i18n.t.settings.historyRamDesc}
          </div>
        </div>
      </label>
      <label
        class="surface-elevated flex cursor-pointer items-start gap-2.5 p-3"
        use:tooltip={ex.settings.tipHistoryRecent}
      >
        <input
          type="radio"
          name="history-mode"
          class="mt-0.5 accent-amber-600"
          checked={draft.history_mode === 'local_recent20'}
          onchange={() => (draft = { ...draft, history_mode: 'local_recent20' as HistoryMode })}
        />
        <div>
          <div class="text-xs font-semibold">{i18n.t.settings.historyRecentLabel}</div>
          <div class="mt-0.5 text-[11px]" style="color: var(--text-secondary);">
            {i18n.t.settings.historyRecentDesc}
          </div>
        </div>
      </label>
      {#if config.history_mode === 'local_recent20' || recentHistoryCount > 0}
        <div class="mt-auto flex items-center justify-between gap-2 border-t pt-2.5" style="border-color: var(--border-subtle);">
          <span class="text-xs font-mono-tabular" style="color: var(--text-muted);">
            {recentHistoryCount} {i18n.t.settings.clearHistoryCountSuffix}
          </span>
          <button
            type="button"
            class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
            use:tooltip={ex.settings.tipClearHistory}
            onclick={() => void onClearRecentHistory()}
          >
            <Icon name="trash" size={13} />
            <span>{i18n.t.settings.clearHistoryButton}</span>
          </button>
        </div>
      {/if}
    </section>
  </div>

  <!-- Custom Glossary -->
  <section class="surface-card flex flex-col gap-3 p-5">
    <div>
      <h2 class="text-sm font-semibold">{i18n.t.settings.glossaryTitle}</h2>
      <p class="mt-0.5 text-xs" style="color: var(--text-secondary);">
        {i18n.t.settings.glossaryDesc}
      </p>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <input
        type="text"
        class="input-field min-w-44 flex-1 px-3 py-1.5 text-xs"
        placeholder={i18n.t.settings.glossaryWrongPlaceholder}
        use:tooltip={ex.settings.tipGlossaryWrong}
        bind:value={wrongWord}
        onkeydown={(ev) => {
          if (ev.key === 'Enter') {
            ev.preventDefault();
            addGlossaryEntry();
          }
        }}
      />
      <input
        type="text"
        class="input-field min-w-44 flex-1 px-3 py-1.5 text-xs"
        placeholder={i18n.t.settings.glossaryCorrectPlaceholder}
        use:tooltip={ex.settings.tipGlossaryCorrect}
        bind:value={correctWord}
        onkeydown={(ev) => {
          if (ev.key === 'Enter') {
            ev.preventDefault();
            addGlossaryEntry();
          }
        }}
      />
      <label
        class="flex items-center gap-1.5 text-xs"
        style="color: var(--text-secondary);"
        use:tooltip={ex.settings.tipGlossaryCase}
      >
        <input type="checkbox" class="accent-amber-600" bind:checked={caseSensitive} />
        <span>{i18n.t.settings.glossaryCaseSensitive}</span>
      </label>
      <label
        class="flex items-center gap-1.5 text-xs"
        style="color: var(--text-secondary);"
        use:tooltip={ex.settings.tipGlossaryWhole}
      >
        <input type="checkbox" class="accent-amber-600" bind:checked={wholeWord} />
        <span>{i18n.t.settings.glossaryWholeWord}</span>
      </label>
      <button
        type="button"
        class="btn-secondary px-3 py-1.5 text-xs"
        use:tooltip={ex.settings.tipGlossaryAdd}
        onclick={addGlossaryEntry}
      >
        {i18n.t.settings.glossaryAddButton}
      </button>
    </div>

    <p class="text-[11px]" style="color: var(--text-muted);">
      {ex.settings.glossaryInvalidHint}
    </p>

    {#if draft.glossary.length === 0}
      <p class="text-xs" style="color: var(--text-muted);">{i18n.t.settings.glossaryEmpty}</p>
    {:else}
      <ul class="flex flex-col gap-1.5">
        {#each draft.glossary as entry, idx (`${entry.wrong}-${idx}`)}
          <li
            class="flex items-center justify-between gap-3 rounded-lg border px-3 py-2 text-xs"
            style="background: var(--bg-input); border-color: var(--border-subtle);"
          >
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-mono-tabular" style="color: var(--danger);">{entry.wrong}</span>
              <span style="color: var(--text-muted);">→</span>
              <span class="font-semibold font-mono-tabular" style="color: var(--ok);">{entry.correct}</span>
              {#if entry.case_sensitive}
                <span class="rounded px-1.5 py-0.5 text-[10px]" style="background: var(--bg-surface-elevated); color: var(--text-muted);">
                  {i18n.t.settings.glossaryCaseSensitive}
                </span>
              {/if}
              {#if entry.whole_word}
                <span class="rounded px-1.5 py-0.5 text-[10px]" style="background: var(--bg-surface-elevated); color: var(--text-muted);">
                  {i18n.t.settings.glossaryWholeWord}
                </span>
              {/if}
            </div>
            <button
              type="button"
              class="rounded p-1 opacity-70 hover:opacity-100"
              style="color: var(--danger);"
              aria-label={i18n.t.settings.glossaryRemoveAria}
              onclick={() => removeGlossaryEntry(idx)}
            >
              <Icon name="trash" size={14} />
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- Logging + Updates -->
  <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
    <section class="surface-card flex flex-col gap-3 p-5">
      <h2 class="text-sm font-semibold">{i18n.t.settings.logsTitle}</h2>
      <div class="flex flex-col gap-1.5">
        <label class="text-xs font-medium" style="color: var(--text-secondary);" for="log-level-select">
          {i18n.t.settings.logLevelLabel}
        </label>
        <select
          id="log-level-select"
          class="input-field px-3 py-2 text-xs"
          use:tooltip={ex.settings.tipLogLevel}
          value={draft.log_level}
          onchange={(ev) => {
            const val = (ev.currentTarget as HTMLSelectElement).value as LogLevel;
            draft = { ...draft, log_level: val };
          }}
        >
          <option value="off">{i18n.t.settings.logOff}</option>
          <option value="error_only">{i18n.t.settings.logErrorOnly}</option>
          <option value="normal">{i18n.t.settings.logNormal}</option>
          <option value="verbose">{i18n.t.settings.logVerbose}</option>
        </select>
      </div>
      <p class="text-xs leading-relaxed" style="color: var(--text-muted);">
        {i18n.t.settings.logNote}
      </p>
      <div class="mt-auto flex flex-wrap gap-2 pt-2">
        <button
          type="button"
          class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
          use:tooltip={ex.settings.tipDiagnostic}
          onclick={(ev) => void handleOpenDiagnostic(ev.currentTarget as HTMLElement)}
        >
          <Icon name="shield" size={14} />
          <span>{i18n.t.settings.diagnosticButton}</span>
        </button>
        <button
          type="button"
          class="btn-danger flex items-center gap-1.5 px-3 py-1.5 text-xs"
          use:tooltip={ex.settings.tipPurgeLogs}
          onclick={handlePurgeLogs}
        >
          <Icon name="trash" size={14} />
          <span>{i18n.t.settings.purgeLogsButton}</span>
        </button>
      </div>
    </section>

    <section class="surface-card flex flex-col gap-3 p-5">
      <div class="flex items-center justify-between gap-2">
        <h2 class="text-sm font-semibold">{i18n.t.settings.updatesTitle}</h2>
        <span
          class="rounded-full border px-2 py-0.5 text-[10px] font-medium"
          style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
        >
          {i18n.t.settings.updatesSignedBadge}
        </span>
      </div>
      <p class="text-xs leading-relaxed" style="color: var(--text-secondary);">
        {i18n.t.settings.updatesDesc}
      </p>

      {#if updateResult}
        <div
          class="rounded-lg border p-3 text-xs"
          style="background: var(--bg-surface-elevated); border-color: var(--border-subtle);"
        >
          <div class="font-mono-tabular">
            {i18n.t.settings.updatesCurrentLabel}: <strong>{updateResult.current_version}</strong>
          </div>
          <p class="mt-1" style="color: var(--text-secondary);">
            {localizeUpdateNote(i18n.lang, updateResult.note_code)}
          </p>
          {#if updateResult.pubkey_pinned !== undefined || updateResult.allow_downgrades === false}
            <div class="mt-2 flex flex-wrap items-center gap-2 text-[11px]">
              {#if updateResult.pubkey_pinned !== undefined}
                <span
                  class="rounded border px-1.5 py-0.5"
                  style="
                    background: {updateResult.pubkey_pinned ? 'var(--ok-soft)' : 'var(--warn-soft)'};
                    border-color: {updateResult.pubkey_pinned ? 'var(--ok-border)' : 'var(--warn-border)'};
                    color: {updateResult.pubkey_pinned ? 'var(--ok)' : 'var(--warn)'};
                  "
                >
                  {updateResult.pubkey_pinned
                    ? ex.settings.updatePolicyNotePinned
                    : ex.settings.updatePolicyNoteUnpinned}
                </span>
              {/if}
              {#if updateResult.allow_downgrades === false}
                <span
                  class="rounded border px-1.5 py-0.5"
                  style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
                >
                  {ex.settings.updateDowngradeLocked}
                </span>
              {/if}
            </div>
          {/if}
        </div>
      {/if}

      <div class="mt-auto flex flex-wrap gap-2 pt-2">
        <button
          type="button"
          class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
          use:tooltip={ex.settings.tipCheckUpdates}
          onclick={handleCheckUpdates}
        >
          <Icon name="refresh" size={14} />
          <span>{i18n.t.settings.checkUpdatesButton}</span>
        </button>
        <button
          type="button"
          class="btn-secondary px-3 py-1.5 text-xs"
          use:tooltip={ex.settings.tipOpenReleases}
          onclick={() => openSafeExternalUrl('https://github.com/orcnt/WHIXPI/releases')}
        >
          {i18n.t.settings.openReleasesButton}
        </button>
      </div>
    </section>
  </div>

  <!-- About & Licenses Mini Card -->
  <section class="surface-card flex flex-wrap items-center justify-between gap-4 p-5">
    <div class="min-w-0">
      <h2 class="text-sm font-semibold">{ex.settings.aboutTitle}</h2>
      <p class="mt-1 text-xs leading-relaxed" style="color: var(--text-secondary);">
        {ex.settings.aboutSubtitle}
      </p>
    </div>
    <div class="flex flex-wrap items-center gap-2">
      {#each aboutLinks as item (item.url)}
        <a
          href={item.url}
          class="btn-secondary rounded-lg px-3 py-1.5 text-xs font-mono-tabular hover:opacity-90"
          use:tooltip={ex.settings.tipAboutLink}
          onclick={(ev) => {
            ev.preventDefault();
            void openSafeExternalUrl(item.url);
          }}
        >
          {item.label}
        </a>
      {/each}
    </div>
  </section>

  <section class="surface-card flex flex-wrap items-center justify-between gap-4 p-5">
    <div class="max-w-xl">
      <h2 class="text-sm font-semibold">{i18n.t.settings.resetConfigTitle}</h2>
      <p class="mt-1 text-xs leading-relaxed" style="color: var(--text-secondary);">
        {i18n.t.settings.resetConfigDesc}
      </p>
    </div>
    <div class="flex flex-wrap items-center gap-2">
      {#if confirmResetOpen}
        <button
          type="button"
          class="btn-secondary px-3 py-2 text-xs"
          disabled={isResetting}
          onclick={() => (confirmResetOpen = false)}
        >
          {i18n.t.settings.resetConfigCancelButton}
        </button>
        <button
          type="button"
          class="btn-danger px-3 py-2 text-xs"
          disabled={isResetting}
          onclick={() => void handleConfirmReset()}
        >
          {i18n.t.settings.resetConfigConfirmButton}
        </button>
      {:else}
        <button
          type="button"
          class="btn-secondary flex items-center gap-1.5 px-3 py-2 text-xs"
          use:tooltip={ex.settings.tipResetConfig}
          onclick={() => (confirmResetOpen = true)}
        >
          <Icon name="refresh" size={14} />
          <span>{i18n.t.settings.resetConfigButton}</span>
        </button>
      {/if}
      {#if isDirty}
        <button
          type="button"
          class="btn-secondary px-3.5 py-2.5 text-xs"
          use:tooltip={ex.settings.tipDiscardConfig}
          onclick={discardChanges}
        >
          {ex.settings.discardButton}
        </button>
      {/if}
      <button
        type="button"
        class="btn-primary px-5 py-2.5 text-xs"
        disabled={isSaving}
        use:tooltip={ex.settings.tipSaveConfig}
        onclick={handleSave}
      >
        {i18n.t.settings.saveConfigButton}
      </button>
    </div>
  </section>
</div>

<!-- Previewable Clean Diagnostic Bundle Modal -->
{#if diagOpen}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center p-4"
    style="background: rgba(12, 11, 9, 0.72);"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) closeDiagModal();
    }}
  >
    <div
      class="surface-card flex max-h-[85vh] w-full max-w-2xl flex-col gap-4 p-6 shadow-2xl"
      role="dialog"
      aria-modal="true"
      aria-labelledby="diag-modal-title"
      tabindex="-1"
      use:modalTrap
    >
      <div class="flex items-start justify-between gap-4">
        <div>
          <h2 id="diag-modal-title" class="text-base font-semibold">
            {i18n.t.settings.diagModalTitle}
          </h2>
          <p class="mt-1 text-xs" style="color: var(--text-secondary);">
            {i18n.t.settings.diagModalDesc}
          </p>
        </div>
        <button
          type="button"
          class="rounded p-1 opacity-70 hover:opacity-100"
          aria-label={i18n.t.settings.diagCloseButton}
          onclick={closeDiagModal}
        >
          <Icon name="x" size={16} />
        </button>
      </div>

      <div
        class="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto rounded-lg border p-3"
        style="background: var(--bg-input); border-color: var(--border-subtle);"
      >
        {#each diagLines as line, idx (`${idx}-${line.slice(0, 12)}`)}
          <div class="flex items-start justify-between gap-2 rounded px-1.5 py-0.5 text-xs font-mono-tabular hover:opacity-95">
            <span class="break-all" style="color: var(--text-primary);">{line}</span>
            <button
              type="button"
              class="shrink-0 rounded p-0.5 opacity-60 hover:opacity-100"
              style="color: var(--danger);"
              aria-label={i18n.t.settings.diagRemoveLineAria}
              onclick={() => (diagLines = diagLines.filter((_, i) => i !== idx))}
            >
              <Icon name="x" size={12} />
            </button>
          </div>
        {/each}
      </div>

      <div class="flex flex-wrap justify-end gap-2">
        <button type="button" class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs" onclick={handleCopyDiag}>
          <Icon name="copy" size={14} />
          <span>{i18n.t.settings.diagCopyButton}</span>
        </button>
        <button type="button" class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs" onclick={handleDownloadDiag}>
          <Icon name="download" size={14} />
          <span>{i18n.t.settings.diagDownloadButton}</span>
        </button>
        <button type="button" class="btn-primary px-4 py-1.5 text-xs" onclick={closeDiagModal}>
          {i18n.t.settings.diagCloseButton}
        </button>
      </div>
    </div>
  </div>
{/if}
