<script lang="ts">
  import Icon from './Icon.svelte';
  import type { ToastItem } from '../types';

  interface Props {
    toasts: ToastItem[];
    onDismiss: (id: number) => void;
    dismissLabel: string;
  }

  let { toasts, onDismiss, dismissLabel }: Props = $props();
</script>

{#if toasts.length > 0}
  <div
    class="fixed right-5 bottom-5 z-50 flex max-w-sm flex-col gap-2"
    role="status"
    aria-live="polite"
  >
    {#each toasts as toast (toast.id)}
      <div
        class="flex items-center gap-3 rounded-lg border px-3.5 py-2.5 text-sm shadow-lg"
        style="
          background: var(--bg-surface-elevated);
          border-color: {toast.tone === 'ok'
            ? 'var(--ok-border)'
            : toast.tone === 'warn'
              ? 'var(--warn-border)'
              : toast.tone === 'error'
                ? 'var(--danger-border)'
                : 'var(--border-strong)'};
          color: var(--text-primary);
        "
      >
        <span
          style="color: {toast.tone === 'ok'
            ? 'var(--ok)'
            : toast.tone === 'warn'
              ? 'var(--warn)'
              : toast.tone === 'error'
                ? 'var(--danger)'
                : 'var(--accent)'};"
        >
          {#if toast.tone === 'ok'}
            <Icon name="check" size={16} />
          {:else if toast.tone === 'warn' || toast.tone === 'error'}
            <Icon name="warn" size={16} />
          {:else}
            <Icon name="shield" size={16} />
          {/if}
        </span>
        <span class="flex-1">{toast.message}</span>
        <button
          type="button"
          class="rounded p-1 opacity-70 hover:opacity-100"
          aria-label={dismissLabel}
          onclick={() => onDismiss(toast.id)}
        >
          <Icon name="x" size={14} />
        </button>
      </div>
    {/each}
  </div>
{/if}
