export type TooltipSource = 'pointer' | 'focus';

export interface TooltipState {
  visible: boolean;
  content: string;
  x: number;
  y: number;
  anchorRect: DOMRect | null;
  source: TooltipSource;
}

const HOVER_DELAY_MS = 700;
const FOCUS_DELAY_MS = 350;

const INITIAL_STATE: TooltipState = {
  visible: false,
  content: '',
  x: 0,
  y: 0,
  anchorRect: null,
  source: 'pointer'
};

let currentState: TooltipState = INITIAL_STATE;
const listeners = new Set<(state: TooltipState) => void>();

let timerId: number | null = null;
let activeNode: HTMLElement | null = null;
let activeContent = '';
let activeSource: TooltipSource = 'pointer';
let pointerX = 0;
let pointerY = 0;
let globalsAttached = false;

function emit(next: TooltipState) {
  currentState = next;
  for (const listener of listeners) {
    listener(currentState);
  }
}

function clearTimer() {
  if (timerId !== null) {
    window.clearTimeout(timerId);
    timerId = null;
  }
}

function detachGlobals() {
  if (!globalsAttached || typeof window === 'undefined') return;
  globalsAttached = false;
  window.removeEventListener('scroll', handleGlobalDismiss, true);
  window.removeEventListener('resize', handleGlobalDismiss, true);
  window.removeEventListener('blur', handleGlobalDismiss);
  window.removeEventListener('pointerdown', handleGlobalDismiss, true);
  window.removeEventListener('keydown', handleGlobalKeydown, true);
}

function handleGlobalDismiss() {
  hideTooltip();
}

function handleGlobalKeydown(ev: KeyboardEvent) {
  if (ev.key === 'Escape') {
    hideTooltip();
  }
}

function attachGlobals() {
  if (globalsAttached || typeof window === 'undefined') return;
  globalsAttached = true;
  window.addEventListener('scroll', handleGlobalDismiss, true);
  window.addEventListener('resize', handleGlobalDismiss, true);
  window.addEventListener('blur', handleGlobalDismiss);
  window.addEventListener('pointerdown', handleGlobalDismiss, true);
  window.addEventListener('keydown', handleGlobalKeydown, true);
}

export function subscribeTooltip(listener: (state: TooltipState) => void): () => void {
  listeners.add(listener);
  listener(currentState);
  return () => {
    listeners.delete(listener);
  };
}

export function hideTooltip(): void {
  clearTimer();
  activeNode = null;
  activeContent = '';
  detachGlobals();
  if (currentState.visible) {
    emit(INITIAL_STATE);
  }
}

function scheduleShow(
  node: HTMLElement,
  content: string,
  source: TooltipSource,
  delayMs: number
) {
  clearTimer();
  activeNode = node;
  activeContent = content;
  activeSource = source;
  attachGlobals();

  timerId = window.setTimeout(() => {
    timerId = null;
    if (activeNode !== node || !node.isConnected) {
      hideTooltip();
      return;
    }
    const text = activeContent.trim();
    if (!text) {
      hideTooltip();
      return;
    }
    const rect = node.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) {
      hideTooltip();
      return;
    }
    emit({
      visible: true,
      content: text,
      x: pointerX,
      y: pointerY,
      anchorRect: rect,
      source: activeSource
    });
  }, delayMs);
}

export function tooltip(
  node: HTMLElement,
  content: string | null | undefined
): { update(next: string | null | undefined): void; destroy(): void } {
  let currentContent = content?.trim() ?? '';

  function onPointerEnter(ev: PointerEvent) {
    if (ev.pointerType === 'touch') return;
    if (!currentContent) return;
    pointerX = ev.clientX;
    pointerY = ev.clientY;
    scheduleShow(node, currentContent, 'pointer', HOVER_DELAY_MS);
  }

  function onPointerMove(ev: PointerEvent) {
    if (activeNode !== node || currentState.visible) return;
    pointerX = ev.clientX;
    pointerY = ev.clientY;
  }

  function onPointerLeave() {
    if (activeNode === node) {
      hideTooltip();
    }
  }

  function onPointerDown() {
    if (activeNode === node) {
      hideTooltip();
    }
  }

  function onFocusIn() {
    if (!currentContent) return;
    scheduleShow(node, currentContent, 'focus', FOCUS_DELAY_MS);
  }

  function onFocusOut() {
    if (activeNode === node) {
      hideTooltip();
    }
  }

  node.addEventListener('pointerenter', onPointerEnter);
  node.addEventListener('pointermove', onPointerMove);
  node.addEventListener('pointerleave', onPointerLeave);
  node.addEventListener('pointerdown', onPointerDown);
  node.addEventListener('focusin', onFocusIn);
  node.addEventListener('focusout', onFocusOut);

  return {
    update(next: string | null | undefined) {
      currentContent = next?.trim() ?? '';
      if (activeNode !== node) return;
      if (!currentContent) {
        hideTooltip();
        return;
      }
      activeContent = currentContent;
      if (currentState.visible) {
        emit({
          ...currentState,
          content: currentContent,
          anchorRect: node.isConnected ? node.getBoundingClientRect() : currentState.anchorRect
        });
      }
    },
    destroy() {
      node.removeEventListener('pointerenter', onPointerEnter);
      node.removeEventListener('pointermove', onPointerMove);
      node.removeEventListener('pointerleave', onPointerLeave);
      node.removeEventListener('pointerdown', onPointerDown);
      node.removeEventListener('focusin', onFocusIn);
      node.removeEventListener('focusout', onFocusOut);
      if (activeNode === node) {
        hideTooltip();
      }
    }
  };
}
