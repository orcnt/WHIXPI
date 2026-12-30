import { i18n } from './i18n/index.svelte';
import {
  downloadModel,
  installWhisperRuntime,
  removeModel,
  removeWhisperRuntime,
  subscribeModelDownloadProgress,
  verifyModel
} from './api';
import type { ModelDownloadProgressDto, ModelStatusDto, ToastItem } from './types';

export const WHISPER_RUNTIME_PROGRESS_ID = 'whisper-cpp-runtime';

export function extractModelError(err: unknown): string {
  const ex = i18n.t.extra;
  const raw = typeof err === 'string' ? err : err instanceof Error ? err.message : '';
  const lower = raw.toLocaleLowerCase('en-US');

  if (lower.includes('license') && (lower.includes('accept') || lower.includes('yellow'))) {
    return ex.models.errYellowLicense;
  }
  if (
    lower.includes('pending_sha256') ||
    lower.includes('pending live') ||
    lower.includes('commit pinning') ||
    lower.includes('not pinned')
  ) {
    return ex.models.errNotPinned;
  }
  if (
    lower.includes('integrity check failed') ||
    lower.includes('hash mismatch') ||
    lower.includes('sha-256') ||
    lower.includes('sha256') ||
    lower.includes('checksum') ||
    lower.includes('digest')
  ) {
    return ex.models.errChecksum;
  }
  if (lower.includes('disk') || lower.includes('space') || lower.includes('enospc')) {
    return ex.models.errDiskSpace;
  }
  if (
    lower.includes('network') ||
    lower.includes('timeout') ||
    lower.includes('dns') ||
    lower.includes('connect') ||
    lower.includes('http')
  ) {
    return raw ? `${ex.models.errNetwork} (${raw})` : ex.models.errNetwork;
  }
  return raw ? `${ex.models.errUnknown} (${raw})` : ex.models.errUnknown;
}

class ModelDownloadStore {
  busyModelId = $state<string | null>(null);
  starterInstalling = $state(false);
  highAccInstalling = $state(false);
  runtimeInstalling = $state(false);
  progressByModel = $state<Record<string, ModelDownloadProgressDto>>({});

  get anyBusy(): boolean {
    return (
      this.starterInstalling ||
      this.highAccInstalling ||
      this.runtimeInstalling ||
      this.busyModelId !== null
    );
  }

  attachProgressListener(): () => void {
    let active = true;
    let unlisten: (() => void) | null = null;
    void subscribeModelDownloadProgress((p) => {
      if (!active) return;
      if (p.stage === 'completed') {
        this.progressByModel = { ...this.progressByModel, [p.model_id]: p };
        window.setTimeout(() => {
          if (!active) return;
          if (this.progressByModel[p.model_id]?.stage === 'completed') {
            const cleaned = { ...this.progressByModel };
            delete cleaned[p.model_id];
            this.progressByModel = cleaned;
          }
        }, 1200);
      } else {
        this.progressByModel = { ...this.progressByModel, [p.model_id]: p };
      }
    }).then((fn) => {
      if (active) {
        unlisten = fn;
      } else {
        fn();
      }
    });
    return () => {
      active = false;
      if (unlisten) unlisten();
    };
  }

  private clearProgress(id: string) {
    if (id in this.progressByModel) {
      const next = { ...this.progressByModel };
      delete next[id];
      this.progressByModel = next;
    }
  }

  async verify(
    model: ModelStatusDto,
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void
  ): Promise<void> {
    if (this.anyBusy) return;
    this.busyModelId = model.id;
    try {
      const ok = await verifyModel(model.id);
      await onRefresh();
      onToast(
        ok ? i18n.t.models.verifyOkToast : i18n.t.models.verifyFailToast,
        ok ? 'ok' : 'error'
      );
    } catch (err) {
      onToast(extractModelError(err), 'error');
    } finally {
      this.busyModelId = null;
    }
  }

  async download(
    model: ModelStatusDto,
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void,
    acceptLicenseId?: string,
    allowInsideBatch = false
  ): Promise<boolean> {
    if (!allowInsideBatch && this.anyBusy) return false;
    this.busyModelId = model.id;
    try {
      await downloadModel(model.id, acceptLicenseId ?? null);
      await onRefresh();
      onToast(i18n.t.models.downloadDoneToast, 'ok');
      return true;
    } catch (err) {
      this.clearProgress(model.id);
      onToast(extractModelError(err), 'error');
      return false;
    } finally {
      this.busyModelId = null;
    }
  }

  async remove(
    model: ModelStatusDto,
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void
  ): Promise<void> {
    if (this.anyBusy) return;
    this.busyModelId = model.id;
    try {
      await removeModel(model.id);
      await onRefresh();
      onToast(i18n.t.models.removeDoneToast, 'info');
    } catch (err) {
      onToast(extractModelError(err), 'error');
    } finally {
      this.busyModelId = null;
    }
  }

  async installRuntime(
    variant: 'cuda' | 'cpu',
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void,
    allowInsideBatch = false
  ): Promise<boolean> {
    if (!allowInsideBatch && this.anyBusy) return false;
    this.runtimeInstalling = true;
    try {
      await installWhisperRuntime(variant);
      await onRefresh();
      onToast(i18n.t.extra.models.runtimeInstalledToast, 'ok');
      return true;
    } catch (err) {
      this.clearProgress(WHISPER_RUNTIME_PROGRESS_ID);
      onToast(extractModelError(err), 'error');
      return false;
    } finally {
      this.runtimeInstalling = false;
    }
  }

  async removeRuntime(
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void
  ): Promise<void> {
    if (this.anyBusy) return;
    this.runtimeInstalling = true;
    try {
      await removeWhisperRuntime();
      await onRefresh();
      onToast(i18n.t.extra.models.runtimeRemovedToast, 'info');
    } catch (err) {
      onToast(extractModelError(err), 'error');
    } finally {
      this.runtimeInstalling = false;
    }
  }

  async installStarterPack(
    missingModels: ModelStatusDto[],
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void
  ): Promise<void> {
    if (this.anyBusy || missingModels.length === 0) return;
    this.starterInstalling = true;
    let failedCount = 0;
    try {
      for (const model of missingModels) {
        const ok = await this.download(model, onRefresh, onToast, undefined, true);
        if (!ok) {
          failedCount++;
          break;
        }
      }
      if (failedCount === 0) {
        onToast(i18n.t.extra.models.starterDoneToast, 'ok');
      } else {
        onToast(i18n.t.extra.models.starterPartialToast, 'warn');
      }
    } finally {
      this.starterInstalling = false;
    }
  }

  async installHighAccPack(
    needsRuntime: boolean,
    preferredVariant: 'cuda' | 'cpu',
    missingModels: ModelStatusDto[],
    onRefresh: () => Promise<void>,
    onToast: (message: string, tone: ToastItem['tone']) => void
  ): Promise<void> {
    if (this.anyBusy || (!needsRuntime && missingModels.length === 0)) return;
    this.highAccInstalling = true;
    let failedCount = 0;
    try {
      if (needsRuntime) {
        const rtOk = await this.installRuntime(preferredVariant, onRefresh, onToast, true);
        if (!rtOk) {
          failedCount++;
        }
      }
      if (failedCount === 0) {
        for (const model of missingModels) {
          const ok = await this.download(model, onRefresh, onToast, undefined, true);
          if (!ok) {
            failedCount++;
            break;
          }
        }
      }
      if (failedCount === 0) {
        onToast(i18n.t.extra.models.highAccDoneToast, 'ok');
      } else {
        onToast(i18n.t.extra.models.highAccPartialToast, 'warn');
      }
    } finally {
      this.highAccInstalling = false;
    }
  }
}

export const modelDownloads = new ModelDownloadStore();
