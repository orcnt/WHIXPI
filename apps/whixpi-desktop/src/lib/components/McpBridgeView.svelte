<script lang="ts">
  import { onMount } from 'svelte';
  import { i18n } from '../i18n/index.svelte';
  import { tooltip } from '../tooltip';
  import {
    getCanonicalSkillMarkdown,
    getMcpClientSnippet,
    pickDirectory,
    triggerTextDownload
  } from '../api';
  import { buildSetupPrompt, buildSkillMarkdown } from '../skills';
  import type { McpClientId, SecurityConfig, ToastItem } from '../types';
  import Icon from './Icon.svelte';

  interface Props {
    security: SecurityConfig;
    onSaveSecurity: (next: SecurityConfig) => Promise<void>;
    onToast: (message: string, tone: ToastItem['tone']) => void;
  }

  let { security, onSaveSecurity, onToast }: Props = $props();

  const ex = $derived(i18n.t.extra);

  let draft = $state<SecurityConfig>({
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
  });
  let syncedRef: SecurityConfig | null = null;

  let newRootInput = $state('');
  let selectedClient = $state<McpClientId>('antigravity');
  let snippetText = $state('');
  let snippetLoading = $state(false);
  let canonicalSkillMd = $state('');
  let isSaving = $state(false);

  onMount(() => {
    let active = true;
    void getCanonicalSkillMarkdown()
      .then((md) => {
        if (active && md.trim()) canonicalSkillMd = md;
      })
      .catch(() => {
        // Fallback to bundled SSOT-synced buildSkillMarkdown()
      });
    return () => {
      active = false;
    };
  });

  function cloneSecurity(src: SecurityConfig): SecurityConfig {
    return {
      ...src,
      allowed_roots: [...src.allowed_roots]
    };
  }

  $effect(() => {
    if (syncedRef !== security) {
      draft = cloneSecurity(security);
      syncedRef = security;
    }
  });

  const isDirty = $derived.by(() => {
    if (
      draft.mcp_enabled !== security.mcp_enabled ||
      draft.mcp_allow_read !== security.mcp_allow_read ||
      draft.mcp_allow_transcribe !== security.mcp_allow_transcribe ||
      draft.mcp_allow_config_glossary !== security.mcp_allow_config_glossary ||
      draft.mcp_allow_model_manage !== security.mcp_allow_model_manage ||
      draft.mcp_allow_batch_queue !== security.mcp_allow_batch_queue ||
      draft.mcp_allow_update_check !== security.mcp_allow_update_check ||
      draft.mcp_allow_update_apply !== security.mcp_allow_update_apply ||
      draft.allow_unverified_local_models !== security.allow_unverified_local_models ||
      draft.allowed_roots.length !== security.allowed_roots.length
    ) {
      return true;
    }
    return draft.allowed_roots.some((r, idx) => r !== security.allowed_roots[idx]);
  });

  $effect(() => {
    const client = selectedClient;
    let active = true;
    snippetLoading = true;
    snippetText = '';
    void getMcpClientSnippet(client)
      .then((res) => {
        if (active) {
          snippetText = res;
          snippetLoading = false;
        }
      })
      .catch(() => {
        if (active) {
          snippetText = '';
          snippetLoading = false;
          onToast(ex.mcp.snippetLoadError, 'error');
        }
      });
    return () => {
      active = false;
    };
  });

  const clients: McpClientId[] = [
    'antigravity',
    'claude-desktop',
    'claude-code',
    'cursor',
    'codex',
    'vscode',
    'gemini-cli',
    'generic'
  ];

  function clientLabel(id: McpClientId): string {
    switch (id) {
      case 'antigravity':
        return i18n.t.mcp.clientAntigravity;
      case 'claude-desktop':
        return i18n.t.mcp.clientClaudeDesktop;
      case 'claude-code':
        return i18n.t.mcp.clientClaudeCode;
      case 'cursor':
        return i18n.t.mcp.clientCursor;
      case 'codex':
        return i18n.t.mcp.clientCodex;
      case 'vscode':
        return i18n.t.mcp.clientVscode;
      case 'gemini-cli':
        return i18n.t.mcp.clientGeminiCli;
      case 'generic':
        return i18n.t.mcp.clientGeneric;
    }
  }

  function addRoot(path: string) {
    const trimmed = path.trim();
    if (!trimmed || draft.allowed_roots.includes(trimmed)) return;
    draft = { ...draft, allowed_roots: [...draft.allowed_roots, trimmed] };
    newRootInput = '';
  }

  async function browseAndAddRoot() {
    try {
      const dir = await pickDirectory();
      if (dir) addRoot(dir);
    } catch (err) {
      const raw = typeof err === 'string' ? err : err instanceof Error ? err.message : '';
      onToast(raw ? `${i18n.t.errors.generic} (${raw})` : i18n.t.errors.generic, 'error');
    }
  }

  function removeRoot(root: string) {
    draft = { ...draft, allowed_roots: draft.allowed_roots.filter((r) => r !== root) };
  }

  function discardChanges() {
    draft = cloneSecurity(security);
    newRootInput = '';
  }

  async function handleSave() {
    isSaving = true;
    try {
      await onSaveSecurity(draft);
    } catch (err) {
      const raw = typeof err === 'string' ? err : err instanceof Error ? err.message : '';
      onToast(raw ? `${i18n.t.errors.generic} (${raw})` : i18n.t.errors.generic, 'error');
    } finally {
      isSaving = false;
    }
  }

  async function copyText(text: string) {
    if (!text.trim()) return;
    try {
      await navigator.clipboard.writeText(text);
      onToast(i18n.t.mcp.copiedToast, 'ok');
    } catch {
      onToast(i18n.t.errors.generic, 'error');
    }
  }

  function currentSkillMarkdown(): string {
    return canonicalSkillMd || buildSkillMarkdown();
  }

  function handleExportSkill() {
    triggerTextDownload('SKILL.md', currentSkillMarkdown());
    onToast(i18n.t.mcp.skillDownloadedToast, 'ok');
  }
</script>

<div class="mx-auto flex max-w-5xl flex-col gap-5">
  <div>
    <h1 class="text-xl font-semibold tracking-tight">{i18n.t.mcp.heading}</h1>
    <p class="mt-1 text-sm" style="color: var(--text-secondary);">
      {i18n.t.mcp.subtitle}
    </p>
  </div>

  <!-- Privilege-Escalation Lock Banner -->
  <div
    class="flex items-start gap-3 rounded-xl border p-4"
    style="background: var(--accent-soft); border-color: var(--accent-border);"
  >
    <span class="mt-0.5 shrink-0" style="color: var(--accent);">
      <Icon name="lock" size={18} />
    </span>
    <div>
      <h2 class="text-sm font-semibold" style="color: var(--text-primary);">
        {i18n.t.mcp.lockBannerTitle}
      </h2>
      <p class="mt-1 text-xs leading-relaxed" style="color: var(--text-secondary);">
        {i18n.t.mcp.lockBannerBody}
      </p>
    </div>
  </div>

  <!-- Master Switch + 6 Independent Permission Switches -->
  <section class="surface-card flex flex-col gap-4 p-5">
    {#if isDirty}
      <div
        class="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 text-xs"
        style="background: var(--warn-soft); border-color: var(--warn-border); color: var(--warn);"
        role="status"
      >
        <div class="flex items-center gap-2">
          <Icon name="warn" size={14} class="shrink-0" />
          <span class="font-medium">{ex.mcp.unsavedBanner}</span>
        </div>
        <button
          type="button"
          class="btn-secondary px-2.5 py-1 text-[11px]"
          use:tooltip={ex.mcp.tipDiscardSecurity}
          onclick={discardChanges}
        >
          {ex.mcp.discardButton}
        </button>
      </div>
    {/if}

    <label
      class="flex cursor-pointer items-center justify-between gap-4 rounded-xl border p-4"
      style="
        background: {draft.mcp_enabled ? 'var(--ok-soft)' : 'var(--bg-surface-elevated)'};
        border-color: {draft.mcp_enabled ? 'var(--ok-border)' : 'var(--border-subtle)'};
      "
      use:tooltip={ex.mcp.tipMaster}
    >
      <div>
        <div class="text-sm font-semibold">{i18n.t.mcp.masterTitle}</div>
        <div class="mt-0.5 text-xs" style="color: var(--text-secondary);">
          {i18n.t.mcp.masterDesc}
        </div>
      </div>
      <input
        type="checkbox"
        class="h-5 w-5 accent-amber-600"
        bind:checked={draft.mcp_enabled}
      />
    </label>

    <div>
      <div class="mb-3 flex flex-wrap items-center justify-between gap-2">
        <h2 class="text-xs font-semibold tracking-wider uppercase" style="color: var(--text-muted);">
          {i18n.t.mcp.switchesTitle}
        </h2>
        {#if !draft.mcp_enabled}
          <span class="text-[11px]" style="color: var(--text-muted);">
            {ex.mcp.masterOffHint}
          </span>
        {/if}
      </div>
      <div class="grid grid-cols-1 gap-2.5 md:grid-cols-2">
        <label
          class="surface-elevated flex items-start justify-between gap-3 p-3.5 transition-opacity"
          class:opacity-55={!draft.mcp_enabled}
          class:cursor-not-allowed={!draft.mcp_enabled}
          class:cursor-pointer={draft.mcp_enabled}
          use:tooltip={ex.mcp.tipSwitch1}
        >
          <div>
            <div class="text-xs font-semibold">{i18n.t.mcp.switch1Title}</div>
            <div class="mt-1 text-[11px]" style="color: var(--text-secondary);">{i18n.t.mcp.switch1Desc}</div>
          </div>
          <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_read} />
        </label>

        <label
          class="surface-elevated flex items-start justify-between gap-3 p-3.5 transition-opacity"
          class:opacity-55={!draft.mcp_enabled}
          class:cursor-not-allowed={!draft.mcp_enabled}
          class:cursor-pointer={draft.mcp_enabled}
          use:tooltip={ex.mcp.tipSwitch2}
        >
          <div>
            <div class="text-xs font-semibold">{i18n.t.mcp.switch2Title}</div>
            <div class="mt-1 text-[11px]" style="color: var(--text-secondary);">{i18n.t.mcp.switch2Desc}</div>
          </div>
          <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_transcribe} />
        </label>

        <label
          class="surface-elevated flex items-start justify-between gap-3 p-3.5 transition-opacity"
          class:opacity-55={!draft.mcp_enabled}
          class:cursor-not-allowed={!draft.mcp_enabled}
          class:cursor-pointer={draft.mcp_enabled}
          use:tooltip={ex.mcp.tipSwitch3}
        >
          <div>
            <div class="text-xs font-semibold">{i18n.t.mcp.switch3Title}</div>
            <div class="mt-1 text-[11px]" style="color: var(--text-secondary);">{i18n.t.mcp.switch3Desc}</div>
          </div>
          <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_config_glossary} />
        </label>

        <label
          class="surface-elevated flex items-start justify-between gap-3 p-3.5 transition-opacity"
          class:opacity-55={!draft.mcp_enabled}
          class:cursor-not-allowed={!draft.mcp_enabled}
          class:cursor-pointer={draft.mcp_enabled}
          use:tooltip={ex.mcp.tipSwitch4}
        >
          <div>
            <div class="text-xs font-semibold">{i18n.t.mcp.switch4Title}</div>
            <div class="mt-1 text-[11px]" style="color: var(--text-secondary);">{i18n.t.mcp.switch4Desc}</div>
          </div>
          <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_model_manage} />
        </label>

        <label
          class="surface-elevated flex items-start justify-between gap-3 p-3.5 transition-opacity"
          class:opacity-55={!draft.mcp_enabled}
          class:cursor-not-allowed={!draft.mcp_enabled}
          class:cursor-pointer={draft.mcp_enabled}
          use:tooltip={ex.mcp.tipSwitch5}
        >
          <div>
            <div class="text-xs font-semibold">{i18n.t.mcp.switch5Title}</div>
            <div class="mt-1 text-[11px]" style="color: var(--text-secondary);">{ex.mcp.switch5DescAccurate}</div>
          </div>
          <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_batch_queue} />
        </label>

        <div
          class="surface-elevated flex flex-col gap-2.5 p-3.5 transition-opacity"
          class:opacity-55={!draft.mcp_enabled}
          class:cursor-not-allowed={!draft.mcp_enabled}
        >
          <label
            class="flex items-start justify-between gap-3"
            class:cursor-not-allowed={!draft.mcp_enabled}
            class:cursor-pointer={draft.mcp_enabled}
            use:tooltip={ex.mcp.tipSwitch6a}
          >
            <div>
              <div class="text-xs font-semibold">{i18n.t.mcp.switch6aTitle}</div>
              <div class="mt-0.5 text-[11px]" style="color: var(--text-secondary);">{ex.mcp.switch6aDescAccurate}</div>
            </div>
            <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_update_check} />
          </label>
          <label
            class="flex items-start justify-between gap-3 border-t pt-2.5"
            style="border-color: var(--border-subtle);"
            class:cursor-not-allowed={!draft.mcp_enabled}
            class:cursor-pointer={draft.mcp_enabled}
            use:tooltip={ex.mcp.tipSwitch6b}
          >
            <div>
              <div class="text-xs font-semibold">{i18n.t.mcp.switch6bTitle}</div>
              <div class="mt-0.5 text-[11px]" style="color: var(--text-secondary);">{i18n.t.mcp.switch6bDesc}</div>
            </div>
            <input type="checkbox" class="mt-0.5 accent-amber-600" disabled={!draft.mcp_enabled} bind:checked={draft.mcp_allow_update_apply} />
          </label>
        </div>
      </div>
    </div>

    <!-- Allowed Roots -->
    <div class="border-t pt-4" style="border-color: var(--border-subtle);">
      <h2 class="text-sm font-semibold">{i18n.t.mcp.rootsTitle}</h2>
      <p class="mt-0.5 text-xs" style="color: var(--text-secondary);">
        {i18n.t.mcp.rootsDesc}
      </p>

      <div class="mt-3 flex flex-wrap gap-2">
        <input
          type="text"
          class="input-field min-w-56 flex-1 px-3 py-1.5 text-xs font-mono-tabular"
          placeholder={i18n.t.mcp.rootPlaceholder}
          use:tooltip={ex.mcp.tipRootInput}
          bind:value={newRootInput}
          onkeydown={(ev) => {
            if (ev.key === 'Enter') addRoot(newRootInput);
          }}
        />
        <button
          type="button"
          class="btn-secondary px-3 py-1.5 text-xs"
          use:tooltip={ex.mcp.tipRootAdd}
          onclick={() => addRoot(newRootInput)}
        >
          {i18n.t.mcp.rootAddButton}
        </button>
        <button
          type="button"
          class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
          use:tooltip={ex.mcp.tipRootBrowse}
          onclick={browseAndAddRoot}
        >
          <Icon name="folder" size={14} />
          <span>{i18n.t.mcp.rootBrowseButton}</span>
        </button>
      </div>

      {#if draft.allowed_roots.length === 0}
        <p class="mt-3 text-xs" style="color: var(--text-muted);">{i18n.t.mcp.rootsEmpty}</p>
      {:else}
        <ul class="mt-3 flex flex-col gap-2">
          {#each draft.allowed_roots as root (root)}
            <li
              class="flex items-center justify-between gap-3 rounded-lg border px-3 py-2 text-xs font-mono-tabular"
              style="background: var(--bg-input); border-color: var(--border-subtle);"
            >
              <span class="truncate">{root}</span>
              <button
                type="button"
                class="rounded p-1 opacity-70 hover:opacity-100"
                style="color: var(--danger);"
                aria-label={i18n.t.mcp.rootRemoveAria}
                use:tooltip={ex.mcp.tipRootRemove}
                onclick={() => removeRoot(root)}
              >
                <Icon name="trash" size={14} />
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <div class="flex flex-wrap items-center justify-end gap-2 border-t pt-4" style="border-color: var(--border-subtle);">
      {#if isDirty}
        <button
          type="button"
          class="btn-secondary px-3.5 py-2 text-xs"
          use:tooltip={ex.mcp.tipDiscardSecurity}
          onclick={discardChanges}
        >
          {ex.mcp.discardButton}
        </button>
      {/if}
      <button
        type="button"
        class="btn-primary px-4 py-2 text-xs"
        disabled={isSaving}
        use:tooltip={ex.mcp.tipSaveSecurity}
        onclick={handleSave}
      >
        {i18n.t.mcp.saveSecurityButton}
      </button>
    </div>
  </section>

  <!-- 8-Client One-Click Setup Center -->
  <section class="surface-card flex flex-col gap-4 p-5">
    <div class="flex flex-wrap items-start justify-between gap-2">
      <div>
        <h2 class="text-sm font-semibold">{i18n.t.mcp.clientCenterTitle}</h2>
        <p class="mt-0.5 text-xs" style="color: var(--text-secondary);">
          {i18n.t.mcp.clientCenterDesc}
        </p>
      </div>
      <span
        class="rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
        style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
      >
        {ex.mcp.skillCanonicalBadge}
      </span>
    </div>

    <div class="flex flex-wrap gap-2">
      {#each clients as client (client)}
        <button
          type="button"
          class="rounded-lg border px-3 py-1.5 text-xs font-medium transition-colors"
          style="
            background: {selectedClient === client ? 'var(--accent-soft)' : 'var(--bg-surface-elevated)'};
            border-color: {selectedClient === client ? 'var(--accent-border)' : 'var(--border-subtle)'};
            color: {selectedClient === client ? 'var(--accent)' : 'var(--text-secondary)'};
          "
          aria-pressed={selectedClient === client}
          use:tooltip={ex.mcp.tipClientTab}
          onclick={() => (selectedClient = client)}
        >
          {clientLabel(client)}
        </button>
      {/each}
    </div>

    <!-- Path 1: Easy Setup via Chat Prompt -->
    <div
      class="flex flex-col gap-3 rounded-xl border p-4"
      style="background: var(--accent-soft); border-color: var(--accent-border);"
    >
      <div>
        <h3 class="text-xs font-semibold" style="color: var(--text-primary);">
          {ex.mcp.easySetupTitle}
        </h3>
        <p class="mt-1 text-xs leading-relaxed" style="color: var(--text-secondary);">
          {ex.mcp.easySetupDesc}
        </p>
      </div>
      <div class="flex flex-wrap items-center gap-2">
        {#if i18n.lang === 'tr'}
          <button
            type="button"
            class="btn-primary flex items-center gap-1.5 px-3.5 py-2 text-xs"
            disabled={snippetLoading || !snippetText}
            use:tooltip={ex.mcp.tipPromptTr}
            onclick={() => copyText(buildSetupPrompt('tr', selectedClient, snippetText))}
          >
            <Icon name="copy" size={14} />
            <span>{i18n.t.mcp.promptTrButton}</span>
          </button>
          <button
            type="button"
            class="btn-secondary px-3 py-2 text-xs"
            disabled={snippetLoading || !snippetText}
            use:tooltip={ex.mcp.tipPromptEn}
            onclick={() => copyText(buildSetupPrompt('en', selectedClient, snippetText))}
          >
            {i18n.t.mcp.promptEnButton}
          </button>
        {:else}
          <button
            type="button"
            class="btn-primary flex items-center gap-1.5 px-3.5 py-2 text-xs"
            disabled={snippetLoading || !snippetText}
            use:tooltip={ex.mcp.tipPromptEn}
            onclick={() => copyText(buildSetupPrompt('en', selectedClient, snippetText))}
          >
            <Icon name="copy" size={14} />
            <span>{i18n.t.mcp.promptEnButton}</span>
          </button>
          <button
            type="button"
            class="btn-secondary px-3 py-2 text-xs"
            disabled={snippetLoading || !snippetText}
            use:tooltip={ex.mcp.tipPromptTr}
            onclick={() => copyText(buildSetupPrompt('tr', selectedClient, snippetText))}
          >
            {i18n.t.mcp.promptTrButton}
          </button>
        {/if}
      </div>
    </div>

    <!-- Path 2: Manual Config + Optional SKILL.md -->
    <div class="surface-elevated flex flex-col gap-3 p-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 class="text-xs font-semibold" style="color: var(--text-primary);">
            {ex.mcp.manualSetupTitle}
          </h3>
          <p class="mt-0.5 text-xs" style="color: var(--text-secondary);">
            {ex.mcp.manualSetupDesc}
          </p>
        </div>
        <button
          type="button"
          class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
          disabled={snippetLoading || !snippetText}
          use:tooltip={ex.mcp.tipCopySnippet}
          onclick={() => copyText(snippetText)}
        >
          <Icon name="copy" size={14} />
          <span>{i18n.t.mcp.copyJsonButton}</span>
        </button>
      </div>

      <pre
        class="overflow-x-auto rounded-lg border p-3.5 text-xs font-mono-tabular leading-relaxed"
        style="background: var(--bg-input); border-color: var(--border-subtle); color: var(--text-primary);"
      >{snippetLoading ? ex.mcp.snippetLoadingLabel : snippetText}</pre>

      <div
        class="flex flex-wrap items-center justify-between gap-3 border-t pt-3"
        style="border-color: var(--border-subtle);"
      >
        <div class="min-w-0 flex-1">
          <div class="text-xs font-medium" style="color: var(--text-primary);">
            {ex.mcp.skillHelperTitle}
          </div>
          <div class="mt-0.5 text-[11px]" style="color: var(--text-secondary);">
            {ex.mcp.skillHelperDesc}
          </div>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <button
            type="button"
            class="btn-secondary px-3 py-1.5 text-xs"
            use:tooltip={ex.mcp.tipSkillCopy}
            onclick={() => copyText(currentSkillMarkdown())}
          >
            {i18n.t.mcp.skillCopyButton}
          </button>
          <button
            type="button"
            class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
            use:tooltip={ex.mcp.tipSkillExport}
            onclick={handleExportSkill}
          >
            <Icon name="download" size={14} />
            <span>{i18n.t.mcp.skillExportButton}</span>
          </button>
        </div>
      </div>
    </div>
  </section>
</div>
