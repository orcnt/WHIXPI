<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { subscribeTooltip, type TooltipState } from '../tooltip';

  interface ParsedLine {
    id: number;
    text: string;
    kind: 'title' | 'warn' | 'body' | 'spacer';
  }

  let tip = $state<TooltipState>({
    visible: false,
    content: '',
    x: 0,
    y: 0,
    anchorRect: null,
    source: 'pointer'
  });

  let tooltipEl = $state<HTMLDivElement | null>(null);
  let posLeft = $state(0);
  let posTop = $state(0);
  let positioned = $state(false);

  const parsedLines = $derived.by<ParsedLine[]>(() => {
    if (!tip.content) return [];
    const rawLines = tip.content.replace(/\r\n/g, '\n').split('\n');
    let seenTitle = false;
    return rawLines.map((raw, idx) => {
      const trimmed = raw.trim();
      if (!trimmed) {
        return { id: idx, text: '', kind: 'spacer' };
      }
      if (trimmed.startsWith('⚠')) {
        return { id: idx, text: trimmed, kind: 'warn' };
      }
      if (!seenTitle) {
        seenTitle = true;
        return { id: idx, text: trimmed, kind: 'title' };
      }
      return { id: idx, text: trimmed, kind: 'body' };
    });
  });

  async function recomputePosition() {
    if (!tip.visible || !tip.anchorRect) {
      positioned = false;
      return;
    }
    await tick();
    if (!tooltipEl || !tip.visible || !tip.anchorRect) return;

    const margin = 10;
    const gap = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const elRect = tooltipEl.getBoundingClientRect();
    const anchor = tip.anchorRect;

    const usePointerCoords = tip.source === 'pointer' && anchor.height > 64;
    let left: number;
    let top: number;

    if (usePointerCoords) {
      left = tip.x + 12;
      top = tip.y + 16;
      if (left + elRect.width + margin > vw) {
        left = tip.x - elRect.width - 12;
      }
      if (top + elRect.height + margin > vh) {
        top = tip.y - elRect.height - 12;
      }
    } else {
      left = anchor.left;
      top = anchor.bottom + gap;
      if (top + elRect.height + margin > vh) {
        const aboveTop = anchor.top - elRect.height - gap;
        if (aboveTop >= margin) {
          top = aboveTop;
        }
      }
    }

    posLeft = Math.max(margin, Math.min(left, Math.max(margin, vw - elRect.width - margin)));
    posTop = Math.max(margin, Math.min(top, Math.max(margin, vh - elRect.height - margin)));
    positioned = true;
  }

  $effect(() => {
    void tip.visible;
    void tip.content;
    void tip.anchorRect;
    void tip.x;
    void tip.y;
    void tip.source;
    void recomputePosition();
  });

  onMount(() => {
    return subscribeTooltip((next) => {
      if (!next.visible) {
        positioned = false;
      }
      tip = next;
    });
  });
</script>

{#if tip.visible && parsedLines.length > 0}
  <div
    bind:this={tooltipEl}
    role="tooltip"
    aria-hidden={!tip.visible}
    class="whixpi-tooltip"
    style="left: {posLeft}px; top: {posTop}px; opacity: {positioned ? 1 : 0};"
  >
    {#each parsedLines as line (line.id)}
      {#if line.kind === 'spacer'}
        <div class="h-1.5"></div>
      {:else if line.kind === 'title'}
        <div class="text-[12.5px] leading-snug font-semibold" style="color: var(--text-primary);">
          {line.text}
        </div>
      {:else if line.kind === 'warn'}
        <div
          class="mt-1.5 rounded border-l-2 px-2 py-1 text-[11.5px] leading-snug font-medium"
          style="color: var(--warn); background: var(--warn-soft); border-left-color: var(--warn);"
        >
          {line.text}
        </div>
      {:else}
        <div class="mt-0.5 text-[12px] leading-relaxed" style="color: var(--text-secondary);">
          {line.text}
        </div>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .whixpi-tooltip {
    position: fixed;
    z-index: 9999;
    pointer-events: none;
    max-width: 380px;
    border: 1px solid var(--accent);
    border-radius: 8px;
    padding: 10px 12px;
    background: var(--bg-tooltip);
    color: var(--text-primary);
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.45);
    transition: opacity 110ms ease;
    word-wrap: break-word;
  }
</style>
