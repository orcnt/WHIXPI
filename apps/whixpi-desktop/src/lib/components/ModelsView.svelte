<script lang="ts">
  import { i18n } from '../i18n/index.svelte';
  import { modelDownloads, WHISPER_RUNTIME_PROGRESS_ID } from '../modelDownloads.svelte';
  import { tooltip } from '../tooltip';
  import { formatBytes, openModelsFolder, openSafeExternalUrl } from '../api';
  import type { HardwareDto, ModelStatusDto, ToastItem } from '../types';
  import Icon from './Icon.svelte';

  const NVIDIA_OPEN_MODEL_LICENSE_URL =
    'https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/';
  const NVIDIA_TRUSTWORTHY_AI_TERMS_URL =
    'https://www.nvidia.com/en-us/agreements/trustworthy-ai/terms/';

  const STARTER_PACK_IDS = [
    'silero-vad-v6.2',
    'qitv-asr-tr-parakeet',
    'omniasr-ctc-300m-int8'
  ] as const;

  const HIGH_ACC_PACK_IDS = [
    'silero-vad-v6.2',
    'bitig-large-v1.0-q5_0',
    'omniasr-ctc-300m-int8'
  ] as const;

  const WHISPER_CUDA_ZIP_BYTES = 735_571_214;
  const WHISPER_CPU_ZIP_BYTES = 9_168_428;

  interface Props {
    models: ModelStatusDto[];
    modelsDir?: string;
    hardware?: HardwareDto | null;
    whisperCliFound?: boolean;
    whisperCliBackend?: 'cuda' | 'cpu' | null;
    transcribeCliFound?: boolean;
    onRefresh: () => Promise<void>;
    onToast: (message: string, tone: ToastItem['tone']) => void;
  }

  let {
    models,
    modelsDir = '',
    hardware = null,
    whisperCliFound = false,
    whisperCliBackend = null,
    transcribeCliFound = false,
    onRefresh,
    onToast
  }: Props = $props();

  const ex = $derived(i18n.t.extra);

  let pendingYellowModel = $state<ModelStatusDto | null>(null);
  let yellowConsentChecked = $state(false);
  let lastTriggerEl: HTMLElement | null = null;
  let confirmRemoveModelId = $state<string | null>(null);
  let confirmRemoveRuntime = $state(false);

  const starterInstalling = $derived(modelDownloads.starterInstalling);
  const highAccInstalling = $derived(modelDownloads.highAccInstalling);
  const runtimeInstalling = $derived(modelDownloads.runtimeInstalling);
  const progressByModel = $derived(modelDownloads.progressByModel);
  const anyBatchBusy = $derived(modelDownloads.anyBusy);

  $effect(() => {
    if (anyBatchBusy) {
      confirmRemoveModelId = null;
      confirmRemoveRuntime = false;
    }
  });

  const hasNvidiaGpu = $derived(
    Boolean(
      hardware?.gpu_name?.toLocaleLowerCase('en-US').includes('nvidia') &&
        (hardware?.total_vram_mb ?? 0) >= 3500
    )
  );
  const preferredWhisperVariant = $derived<'cuda' | 'cpu'>(hasNvidiaGpu ? 'cuda' : 'cpu');
  const whisperRuntimeZipBytes = $derived(
    hasNvidiaGpu ? WHISPER_CUDA_ZIP_BYTES : WHISPER_CPU_ZIP_BYTES
  );
  const runtimeProgress = $derived(progressByModel[WHISPER_RUNTIME_PROGRESS_ID]);

  function isPinnedModel(model: ModelStatusDto): boolean {
    return model.pinned !== false && model.total_bytes > 0;
  }

  function isModelReady(model: ModelStatusDto): boolean {
    return model.installed && model.verified;
  }

  function localizeKind(kind: string): string {
    switch (kind) {
      case 'vad':
        return ex.models.kinds.vad;
      case 'asr':
        return ex.models.kinds.asr;
      case 'aligner':
        return ex.models.kinds.aligner;
      case 'vocal':
        return ex.models.kinds.vocal;
      default:
        return kind;
    }
  }

  function localizeProgressStage(stage: string): string {
    switch (stage) {
      case 'downloading':
        return ex.models.stageDownloading;
      case 'verifying_sha256':
        return ex.models.stageVerifying;
      case 'installing':
        return ex.models.stageInstalling;
      case 'completed':
        return ex.models.stageCompleted;
      default:
        return ex.models.stageDownloading;
    }
  }

  const starterModels = $derived(
    STARTER_PACK_IDS.map((id) => models.find((m) => m.id === id)).filter(
      (m): m is ModelStatusDto => m !== undefined
    )
  );
  const missingStarterModels = $derived(
    starterModels.filter((m) => !isModelReady(m) && isPinnedModel(m))
  );
  const starterReady = $derived(
    starterModels.length === STARTER_PACK_IDS.length &&
      starterModels.every(isModelReady)
  );
  const starterMissingBytes = $derived(
    missingStarterModels.reduce((acc, m) => acc + m.total_bytes, 0)
  );

  const highAccModels = $derived(
    HIGH_ACC_PACK_IDS.map((id) => models.find((m) => m.id === id)).filter(
      (m): m is ModelStatusDto => m !== undefined
    )
  );
  const missingHighAccModels = $derived(
    highAccModels.filter((m) => !isModelReady(m) && isPinnedModel(m))
  );
  const highAccReady = $derived(
    highAccModels.length === HIGH_ACC_PACK_IDS.length &&
      highAccModels.every(isModelReady) &&
      whisperCliFound
  );
  const highAccMissingBytes = $derived(
    missingHighAccModels.reduce((acc, m) => acc + m.total_bytes, 0) +
      (whisperCliFound ? 0 : whisperRuntimeZipBytes)
  );

  async function handleOpenModelsFolder() {
    try {
      await openModelsFolder();
    } catch {
      onToast(ex.models.openModelsFolderError, 'error');
    }
  }

  const openModelsFolderTooltip = $derived(
    modelsDir
      ? `${ex.models.tipOpenModelsFolder}\n• ${ex.models.modelsDirLabel}: ${modelsDir}`
      : ex.models.tipOpenModelsFolder
  );

  async function handleVerify(model: ModelStatusDto) {
    await modelDownloads.verify(model, onRefresh, onToast);
  }

  async function performDownload(model: ModelStatusDto, acceptLicenseId?: string): Promise<boolean> {
    return modelDownloads.download(model, onRefresh, onToast, acceptLicenseId);
  }

  async function performInstallWhisperRuntime(): Promise<boolean> {
    return modelDownloads.installRuntime(preferredWhisperVariant, onRefresh, onToast);
  }

  async function handleRemoveWhisperRuntime() {
    confirmRemoveRuntime = false;
    await modelDownloads.removeRuntime(onRefresh, onToast);
  }

  async function handleInstallStarterPack() {
    await modelDownloads.installStarterPack(missingStarterModels, onRefresh, onToast);
  }

  async function handleInstallHighAccPack() {
    await modelDownloads.installHighAccPack(
      !whisperCliFound,
      preferredWhisperVariant,
      missingHighAccModels,
      onRefresh,
      onToast
    );
  }

  function handleDownloadClick(model: ModelStatusDto, triggerEl?: HTMLElement | null) {
    if (!isPinnedModel(model)) return;
    if (model.badge === 'yellow') {
      lastTriggerEl = triggerEl ?? (document.activeElement as HTMLElement | null);
      yellowConsentChecked = false;
      pendingYellowModel = model;
      return;
    }
    void performDownload(model);
  }

  function closeYellowModal() {
    pendingYellowModel = null;
    const prev = lastTriggerEl;
    lastTriggerEl = null;
    if (prev && prev.isConnected) {
      queueMicrotask(() => prev.focus());
    }
  }

  async function confirmYellowDownload() {
    if (!pendingYellowModel || !yellowConsentChecked) return;
    const model = pendingYellowModel;
    closeYellowModal();
    await performDownload(model, model.license_id);
  }

  async function handleRemove(model: ModelStatusDto) {
    confirmRemoveModelId = null;
    await modelDownloads.remove(model, onRefresh, onToast);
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
      const firstInput = node.querySelector<HTMLElement>('input[type="checkbox"]:not([disabled])');
      (firstInput ?? items[0] ?? node).focus();
    });

    const onKeydown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        closeYellowModal();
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
</script>

<div class="mx-auto flex max-w-5xl flex-col gap-5">
  <div class="flex flex-wrap items-end justify-between gap-3">
    <div>
      <h1 class="text-xl font-semibold tracking-tight">{i18n.t.models.heading}</h1>
      <p class="mt-1 text-sm" style="color: var(--text-secondary);">
        {i18n.t.models.subtitle}
      </p>
    </div>
    <div class="flex flex-wrap items-center gap-2">
      <button
        type="button"
        class="btn-secondary flex items-center gap-1.5 px-3 py-2 text-xs"
        use:tooltip={openModelsFolderTooltip}
        onclick={() => void handleOpenModelsFolder()}
      >
        <Icon name="folder" size={14} />
        <span>{ex.models.openModelsFolderButton}</span>
      </button>
      <button
        type="button"
        class="btn-secondary flex items-center gap-1.5 px-3 py-2 text-xs"
        use:tooltip={ex.models.tipRefresh}
        onclick={onRefresh}
      >
        <Icon name="refresh" size={14} />
        <span>{i18n.t.models.refreshButton}</span>
      </button>
    </div>
  </div>

  <!-- Dual Starter Packs Grid (Standard Fast vs High Accuracy) -->
  {#if starterModels.length > 0 || highAccModels.length > 0}
    <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
      <!-- 1. Standard Starter Pack (CPU/Fast) -->
      {#if starterModels.length > 0}
        <section
          class="surface-card flex flex-col justify-between gap-4 p-4"
          style="border-color: {starterReady ? 'var(--ok-border)' : 'var(--accent-border)'};"
        >
          <div class="min-w-0">
            <div class="flex flex-wrap items-center gap-2">
              <h2 class="text-sm font-semibold">{ex.models.starterTitle}</h2>
              {#if starterReady}
                <span
                  class="rounded-full border px-2.5 py-0.5 text-[11px] font-semibold"
                  style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
                >
                  {ex.models.starterReadyBadge}
                </span>
              {:else}
                <span
                  class="rounded-full border px-2 py-0.5 text-[11px] font-mono-tabular"
                  style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
                >
                  {`${ex.models.starterMissingLabel}: ${formatBytes(starterMissingBytes)}`}
                </span>
              {/if}
            </div>
            <p class="mt-1.5 text-xs leading-relaxed" style="color: var(--text-secondary);">
              {ex.models.starterDesc}
            </p>
            <div class="mt-2.5 flex flex-wrap items-center gap-1.5">
              {#each starterModels as sm (sm.id)}
                {@const ready = isModelReady(sm)}
                <span
                  class="inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11px] font-mono-tabular"
                  style="
                    background: {ready ? 'var(--ok-soft)' : sm.installed ? 'var(--warn-soft)' : 'var(--bg-surface-elevated)'};
                    border-color: {ready ? 'var(--ok-border)' : sm.installed ? 'var(--warn-border)' : 'var(--border-subtle)'};
                    color: {ready ? 'var(--ok)' : sm.installed ? 'var(--warn)' : 'var(--text-muted)'};
                  "
                  use:tooltip={sm.installed && !sm.verified ? ex.models.unverifiedChipHint : ''}
                >
                  {#if ready}
                    <Icon name="check" size={11} />
                  {:else if sm.installed}
                    <Icon name="warn" size={11} />
                  {/if}
                  <span>{sm.id}</span>
                </span>
              {/each}
            </div>
          </div>

          {#if !starterReady}
            <div class="flex justify-end">
              <button
                type="button"
                class="btn-primary flex items-center gap-1.5 px-4 py-2 text-xs"
                disabled={anyBatchBusy}
                use:tooltip={ex.models.tipStarterInstall}
                onclick={() => void handleInstallStarterPack()}
              >
                <Icon name="download" size={14} />
                <span>{starterInstalling ? ex.models.starterInstallingLabel : ex.models.starterInstallButton}</span>
              </button>
            </div>
          {/if}
        </section>
      {/if}

      <!-- 2. High-Accuracy Pack (Bitig Large v1.0 + whisper.cpp Runner) -->
      {#if highAccModels.length > 0}
        <section
          class="surface-card flex flex-col justify-between gap-4 p-4"
          style="border-color: {highAccReady ? 'var(--ok-border)' : 'var(--border-strong)'};"
        >
          <div class="min-w-0">
            <div class="flex flex-wrap items-center gap-2">
              <h2 class="text-sm font-semibold">{ex.models.highAccTitle}</h2>
              {#if highAccReady}
                <span
                  class="rounded-full border px-2.5 py-0.5 text-[11px] font-semibold"
                  style="background: var(--ok-soft); border-color: var(--ok-border); color: var(--ok);"
                >
                  {ex.models.highAccReadyBadge}
                </span>
              {:else}
                <span
                  class="rounded-full border px-2 py-0.5 text-[11px] font-mono-tabular"
                  style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
                >
                  {`${ex.models.starterMissingLabel}: ${formatBytes(highAccMissingBytes)}`}
                </span>
              {/if}
              <span
                class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                style="
                  background: {hasNvidiaGpu ? 'var(--ok-soft)' : 'var(--warn-soft)'};
                  border-color: {hasNvidiaGpu ? 'var(--ok-border)' : 'var(--warn-border)'};
                  color: {hasNvidiaGpu ? 'var(--ok)' : 'var(--warn)'};
                "
                use:tooltip={hasNvidiaGpu ? ex.models.tipHighAccGpuReady : ex.models.tipHighAccCpuWarn}
              >
                {hasNvidiaGpu ? ex.models.highAccGpuReadyBadge : ex.models.highAccCpuWarnBadge}
              </span>
            </div>
            <p class="mt-1.5 text-xs leading-relaxed" style="color: var(--text-secondary);">
              {ex.models.highAccDesc}
            </p>
            <div class="mt-2.5 flex flex-wrap items-center gap-1.5">
              {#each highAccModels as hm (hm.id)}
                {@const ready = isModelReady(hm)}
                <span
                  class="inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11px] font-mono-tabular"
                  style="
                    background: {ready ? 'var(--ok-soft)' : hm.installed ? 'var(--warn-soft)' : 'var(--bg-surface-elevated)'};
                    border-color: {ready ? 'var(--ok-border)' : hm.installed ? 'var(--warn-border)' : 'var(--border-subtle)'};
                    color: {ready ? 'var(--ok)' : hm.installed ? 'var(--warn)' : 'var(--text-muted)'};
                  "
                  use:tooltip={hm.installed && !hm.verified ? ex.models.unverifiedChipHint : ''}
                >
                  {#if ready}
                    <Icon name="check" size={11} />
                  {:else if hm.installed}
                    <Icon name="warn" size={11} />
                  {/if}
                  <span>{hm.id}</span>
                </span>
              {/each}
              <span
                class="inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11px] font-mono-tabular"
                style="
                  background: {whisperCliFound ? 'var(--ok-soft)' : 'var(--bg-surface-elevated)'};
                  border-color: {whisperCliFound ? 'var(--ok-border)' : 'var(--border-subtle)'};
                  color: {whisperCliFound ? 'var(--ok)' : 'var(--text-muted)'};
                "
              >
                {#if whisperCliFound}
                  <Icon name="check" size={11} />
                {/if}
                <span>
                  {whisperCliFound
                    ? whisperCliBackend === 'cuda'
                      ? ex.models.highAccRuntimeChipCuda
                      : ex.models.highAccRuntimeChipCpu
                    : hasNvidiaGpu
                      ? ex.models.highAccRuntimeChipCuda
                      : ex.models.highAccRuntimeChipCpu}
                </span>
              </span>
            </div>
            <p class="mt-2 text-[11px]" style="color: var(--text-muted);">
              {hasNvidiaGpu ? ex.models.highAccRuntimeNoteCuda : ex.models.highAccRuntimeNoteCpu}
            </p>
          </div>

          {#if runtimeProgress}
            <div
              class="flex flex-col gap-1.5 rounded-lg border px-3 py-2.5"
              style="background: var(--bg-surface-elevated); border-color: var(--accent-border);"
            >
              <div class="flex flex-wrap items-center justify-between gap-2 text-xs">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="font-semibold" style="color: var(--accent);">
                    {localizeProgressStage(runtimeProgress.stage)}
                  </span>
                  <span class="truncate font-mono-tabular text-[11px]" style="color: var(--text-secondary);">
                    {runtimeProgress.file_name}
                  </span>
                </div>
                <div class="flex items-center gap-2 font-mono-tabular text-[11px]" style="color: var(--text-secondary);">
                  {#if runtimeProgress.total_bytes > 0}
                    <span>{`${formatBytes(runtimeProgress.downloaded_bytes)} / ${formatBytes(runtimeProgress.total_bytes)}`}</span>
                  {/if}
                  <strong style="color: var(--text-primary);">{`${Math.min(100, Math.max(0, runtimeProgress.percent))}%`}</strong>
                </div>
              </div>
              <div
                class="h-1.5 w-full overflow-hidden rounded-full"
                style="background: var(--bg-input);"
                role="progressbar"
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow={Math.min(100, Math.max(0, runtimeProgress.percent))}
              >
                <div
                  class="h-full rounded-full transition-all duration-150"
                  style="width: {Math.min(100, Math.max(0, runtimeProgress.percent))}%; background: {runtimeProgress.stage === 'completed' ? 'var(--ok)' : 'var(--accent)'};"
                ></div>
              </div>
            </div>
          {/if}

          {#if !highAccReady}
            <div class="flex justify-end">
              <button
                type="button"
                class="btn-primary flex items-center gap-1.5 px-4 py-2 text-xs"
                disabled={anyBatchBusy}
                use:tooltip={ex.models.tipHighAccInstall}
                onclick={() => void handleInstallHighAccPack()}
              >
                <Icon name="download" size={14} />
                <span>{highAccInstalling ? ex.models.highAccInstallingLabel : ex.models.highAccInstallButton}</span>
              </button>
            </div>
          {/if}
        </section>
      {/if}
    </div>
  {/if}

  <div
    class="flex items-center gap-2.5 rounded-xl border px-4 py-3 text-xs"
    style="background: var(--bg-surface); border-color: var(--border-subtle); color: var(--text-secondary);"
  >
    <span style="color: var(--accent);"><Icon name="lock" size={16} /></span>
    <span>{i18n.t.models.policyNote}</span>
  </div>

  {#if models.length === 0}
    <div class="surface-card p-10 text-center text-sm" style="color: var(--text-muted);">
      {i18n.t.models.emptyList}
    </div>
  {:else}
    <div class="flex flex-col gap-3">
      {#each models as model (model.id)}
        {@const pinned = isPinnedModel(model)}
        {@const progress = progressByModel[model.id]}
        <article class="surface-card flex flex-col gap-3 p-4">
          <div class="flex flex-wrap items-center justify-between gap-4">
            <div class="min-w-0 flex-1">
              <div class="flex flex-wrap items-center gap-2">
                <h2 class="text-sm font-semibold">{model.display_name}</h2>
                <span
                  class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                  style="
                    background: {model.badge === 'green' ? 'var(--ok-soft)' : 'var(--warn-soft)'};
                    border-color: {model.badge === 'green' ? 'var(--ok-border)' : 'var(--warn-border)'};
                    color: {model.badge === 'green' ? 'var(--ok)' : 'var(--warn)'};
                  "
                  use:tooltip={model.badge === 'green' ? ex.models.tipBadgeGreen : ex.models.tipBadgeYellow}
                >
                  {model.badge === 'green' ? i18n.t.models.greenBadge : i18n.t.models.yellowBadge}
                </span>
                {#if model.id === 'bitig-large-v1.0-q5_0'}
                  <span
                    class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                    style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
                    use:tooltip={ex.models.tipOptionalGpuBadge}
                  >
                    {ex.models.optionalGpuBadge}
                  </span>
                  <span
                    class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                    style="
                      background: {whisperCliFound ? 'var(--ok-soft)' : 'var(--warn-soft)'};
                      border-color: {whisperCliFound ? 'var(--ok-border)' : 'var(--warn-border)'};
                      color: {whisperCliFound ? 'var(--ok)' : 'var(--warn)'};
                    "
                  >
                    {whisperCliFound
                      ? whisperCliBackend === 'cuda'
                        ? ex.models.runtimeReadyCudaBadge
                        : ex.models.runtimeReadyCpuBadge
                      : ex.models.runtimeMissingBadge}
                  </span>
                {:else if model.id === 'nizarcan-parakeet-tr-en-0.6b'}
                  <span
                    class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                    style="background: var(--accent-soft); border-color: var(--accent-border); color: var(--accent);"
                    use:tooltip={ex.models.tipOptionalGpuTrEnBadge}
                  >
                    {ex.models.optionalGpuTrEnBadge}
                  </span>
                {/if}
                {#if !pinned}
                  <span
                    class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                    style="background: var(--bg-surface-elevated); border-color: var(--border-strong); color: var(--text-muted);"
                    use:tooltip={ex.models.tipComingSoon}
                  >
                    {ex.models.comingSoonBadge}
                  </span>
                {:else if model.installed}
                  <span
                    class="rounded-full border px-2 py-0.5 text-[11px] font-medium"
                    style="
                      background: {model.verified ? 'var(--ok-soft)' : 'var(--danger-soft)'};
                      border-color: {model.verified ? 'var(--ok-border)' : 'var(--danger-border)'};
                      color: {model.verified ? 'var(--ok)' : 'var(--danger)'};
                    "
                  >
                    {model.verified ? i18n.t.models.verifiedBadge : i18n.t.models.unverifiedBadge}
                  </span>
                {/if}
              </div>

              <div class="mt-2 flex flex-wrap items-center gap-4 text-xs" style="color: var(--text-muted);">
                <span>
                  {i18n.t.models.kindLabel}:
                  <strong style="color: var(--text-secondary);">{localizeKind(model.kind)}</strong>
                </span>
                <span>
                  {i18n.t.models.licenseLabel}:
                  <strong class="font-mono-tabular" style="color: var(--text-secondary);">{model.license_id}</strong>
                </span>
                <span>
                  {i18n.t.models.sizeLabel}:
                  <strong class="font-mono-tabular" style="color: var(--text-secondary);">
                    {pinned ? formatBytes(model.total_bytes) : ex.models.sizePendingLabel}
                  </strong>
                </span>
                {#if pinned}
                  <span>
                    {model.installed ? i18n.t.models.installedBadge : i18n.t.models.notInstalledBadge}
                  </span>
                {/if}
              </div>

              {#if !pinned}
                <p class="mt-1.5 text-[11px]" style="color: var(--text-muted);">
                  {ex.models.comingSoonNote}
                </p>
              {:else if model.id === 'bitig-large-v1.0-q5_0'}
                <p class="mt-1.5 text-[11px]" style="color: var(--text-muted);">
                  {ex.models.bitigCv27Note}
                </p>
              {:else if model.id === 'nizarcan-parakeet-tr-en-0.6b' && !transcribeCliFound}
                <p class="mt-1.5 text-[11px]" style="color: var(--text-muted);">
                  {ex.models.nizarcanRunnerMissingNote}
                </p>
              {/if}
            </div>

            <div class="flex shrink-0 flex-wrap items-center gap-2">
              {#if model.id === 'bitig-large-v1.0-q5_0'}
                {#if !whisperCliFound}
                  <button
                    type="button"
                    class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    use:tooltip={ex.models.tipRuntimeInstall}
                    onclick={() => void performInstallWhisperRuntime()}
                  >
                    <Icon name="download" size={14} />
                    <span>{runtimeInstalling ? ex.models.runtimeInstallingLabel : ex.models.runtimeInstallButton}</span>
                  </button>
                {:else if confirmRemoveRuntime}
                  <button
                    type="button"
                    class="btn-secondary px-2.5 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    onclick={() => (confirmRemoveRuntime = false)}
                  >
                    {ex.models.cancelRemoveButton}
                  </button>
                  <button
                    type="button"
                    class="btn-danger flex items-center gap-1.5 px-2.5 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    onclick={() => void handleRemoveWhisperRuntime()}
                  >
                    <Icon name="trash" size={13} />
                    <span>{ex.models.confirmRemoveRuntimeButton}</span>
                  </button>
                {:else}
                  <button
                    type="button"
                    class="btn-secondary flex items-center gap-1.5 px-2.5 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    use:tooltip={ex.models.tipRuntimeRemove}
                    onclick={() => {
                      confirmRemoveModelId = null;
                      confirmRemoveRuntime = true;
                    }}
                  >
                    <Icon name="trash" size={13} />
                    <span>{ex.models.runtimeRemoveButton}</span>
                  </button>
                {/if}
              {/if}

              {#if !pinned}
                <span class="inline-block cursor-not-allowed" use:tooltip={ex.models.tipComingSoon}>
                  <button
                    type="button"
                    class="btn-secondary pointer-events-none cursor-not-allowed px-3 py-1.5 text-xs opacity-60"
                    disabled
                  >
                    {ex.models.comingSoonBadge}
                  </button>
                </span>
              {:else if !model.installed}
                <button
                  type="button"
                  class="btn-primary flex items-center gap-1.5 px-3.5 py-1.5 text-xs"
                  disabled={anyBatchBusy}
                  use:tooltip={model.badge === 'yellow' ? ex.models.tipDownloadYellow : ex.models.tipDownload}
                  onclick={(ev) => handleDownloadClick(model, ev.currentTarget as HTMLElement)}
                >
                  <Icon name="download" size={14} />
                  <span>{i18n.t.models.downloadButton}</span>
                </button>
              {:else}
                <button
                  type="button"
                  class="btn-secondary flex items-center gap-1.5 px-3 py-1.5 text-xs"
                  disabled={anyBatchBusy}
                  use:tooltip={ex.models.tipVerify}
                  onclick={() => handleVerify(model)}
                >
                  <Icon name="shield" size={14} />
                  <span>{i18n.t.models.verifyButton}</span>
                </button>
                {#if confirmRemoveModelId === model.id}
                  <button
                    type="button"
                    class="btn-secondary px-2.5 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    onclick={() => (confirmRemoveModelId = null)}
                  >
                    {ex.models.cancelRemoveButton}
                  </button>
                  <button
                    type="button"
                    class="btn-danger flex items-center gap-1.5 px-3 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    onclick={() => void handleRemove(model)}
                  >
                    <Icon name="trash" size={14} />
                    <span>{ex.models.confirmRemoveModelButton}</span>
                  </button>
                {:else}
                  <button
                    type="button"
                    class="btn-danger flex items-center gap-1.5 px-3 py-1.5 text-xs"
                    disabled={anyBatchBusy}
                    use:tooltip={ex.models.tipRemove}
                    onclick={() => {
                      confirmRemoveRuntime = false;
                      confirmRemoveModelId = model.id;
                    }}
                  >
                    <Icon name="trash" size={14} />
                    <span>{i18n.t.models.removeButton}</span>
                  </button>
                {/if}
              {/if}
            </div>
          </div>

          {#if progress}
            <div
              class="flex flex-col gap-1.5 rounded-lg border px-3 py-2.5"
              style="background: var(--bg-surface-elevated); border-color: var(--accent-border);"
            >
              <div class="flex flex-wrap items-center justify-between gap-2 text-xs">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="font-semibold" style="color: var(--accent);">
                    {localizeProgressStage(progress.stage)}
                  </span>
                  <span class="truncate font-mono-tabular text-[11px]" style="color: var(--text-secondary);">
                    {progress.file_name}
                    {#if progress.file_count > 1}
                      {` · ${ex.models.fileProgressLabel} ${progress.file_index}/${progress.file_count}`}
                    {/if}
                  </span>
                </div>
                <div class="flex items-center gap-2 font-mono-tabular text-[11px]" style="color: var(--text-secondary);">
                  {#if progress.total_bytes > 0}
                    <span>{`${formatBytes(progress.downloaded_bytes)} / ${formatBytes(progress.total_bytes)}`}</span>
                  {/if}
                  <strong style="color: var(--text-primary);">{`${Math.min(100, Math.max(0, progress.percent))}%`}</strong>
                </div>
              </div>
              <div
                class="h-1.5 w-full overflow-hidden rounded-full"
                style="background: var(--bg-input);"
                role="progressbar"
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow={Math.min(100, Math.max(0, progress.percent))}
              >
                <div
                  class="h-full rounded-full transition-all duration-150"
                  style="width: {Math.min(100, Math.max(0, progress.percent))}%; background: {progress.stage === 'completed' ? 'var(--ok)' : 'var(--accent)'};"
                ></div>
              </div>
            </div>
          {/if}
        </article>
      {/each}
    </div>
  {/if}
</div>

{#if pendingYellowModel}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center p-4"
    style="background: rgba(12, 11, 9, 0.72);"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) closeYellowModal();
    }}
  >
    <div
      class="surface-card flex w-full max-w-lg flex-col gap-4 p-6 shadow-2xl"
      style="border-color: var(--warn-border);"
      role="dialog"
      aria-modal="true"
      aria-labelledby="yellow-license-title"
      tabindex="-1"
      use:modalTrap
    >
      <div class="flex items-center gap-2.5" style="color: var(--warn);">
        <Icon name="warn" size={20} />
        <h2 id="yellow-license-title" class="text-base font-semibold" style="color: var(--text-primary);">
          {i18n.t.models.yellowModalTitle}
        </h2>
      </div>
      <div class="rounded-lg border p-3 text-xs" style="background: var(--bg-surface-elevated); border-color: var(--border-subtle);">
        <div class="font-semibold" style="color: var(--text-primary);">{pendingYellowModel.display_name}</div>
        <div class="mt-1 font-mono-tabular" style="color: var(--warn);">{pendingYellowModel.license_id}</div>
      </div>
      <p class="text-xs leading-relaxed" style="color: var(--text-secondary);">
        {i18n.t.models.yellowModalBody}
      </p>
      <div class="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs">
        <a
          href={NVIDIA_OPEN_MODEL_LICENSE_URL}
          class="underline underline-offset-2 hover:opacity-85"
          style="color: var(--accent);"
          use:tooltip={ex.models.tipYellowLink}
          onclick={(ev) => {
            ev.preventDefault();
            void openSafeExternalUrl(NVIDIA_OPEN_MODEL_LICENSE_URL);
          }}
        >
          {i18n.t.models.yellowModalLicenseLinkLabel}
        </a>
        <a
          href={NVIDIA_TRUSTWORTHY_AI_TERMS_URL}
          class="underline underline-offset-2 hover:opacity-85"
          style="color: var(--accent);"
          use:tooltip={ex.models.tipYellowLink}
          onclick={(ev) => {
            ev.preventDefault();
            void openSafeExternalUrl(NVIDIA_TRUSTWORTHY_AI_TERMS_URL);
          }}
        >
          {i18n.t.models.yellowModalTrustworthyLinkLabel}
        </a>
      </div>
      <label class="flex cursor-pointer items-start gap-2.5 text-xs" style="color: var(--text-primary);">
        <input
          type="checkbox"
          class="mt-0.5 accent-amber-600"
          bind:checked={yellowConsentChecked}
        />
        <span>{i18n.t.models.yellowModalCheckbox}</span>
      </label>
      <div class="flex justify-end gap-2 pt-2">
        <button
          type="button"
          class="btn-secondary px-3.5 py-2 text-xs"
          onclick={closeYellowModal}
        >
          {i18n.t.models.yellowModalCancel}
        </button>
        <button
          type="button"
          class="btn-primary px-4 py-2 text-xs"
          disabled={!yellowConsentChecked}
          onclick={confirmYellowDownload}
        >
          {i18n.t.models.yellowModalConfirm}
        </button>
      </div>
    </div>
  </div>
{/if}
