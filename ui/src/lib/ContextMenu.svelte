<script lang="ts" module>
  export interface MenuItem {
    label?: string;
    icon?: string;
    hint?: string;
    danger?: boolean;
    disabled?: boolean;
    separator?: boolean;
    action?: () => void | Promise<void>;
  }
</script>

<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount } from "svelte";

  let { x, y, items, onClose, right = false }: {
    x: number;
    y: number;
    items: MenuItem[];
    onClose: () => void;
    /** `x` is the menu's right edge (menus under a button at the right of the window). */
    right?: boolean;
  } = $props();
  let el: HTMLDivElement | undefined = $state();
  /** Where it fits on screen, once measured; until then it opens at the pointer. */
  let pos = $state<{ left: number; top: number } | null>(null);

  onMount(() => {
    const r = el!.getBoundingClientRect();
    pos = {
      left: Math.min(right ? x - r.width : x, window.innerWidth - r.width - 6),
      top: Math.min(y, window.innerHeight - r.height - 6),
    };
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent && e.key !== "Escape") return;
      if (e.type === "pointerdown" && el?.contains(e.target as Node)) return;
      onClose();
    };
    window.addEventListener("pointerdown", close, true);
    window.addEventListener("keydown", close, true);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("pointerdown", close, true);
      window.removeEventListener("keydown", close, true);
      window.removeEventListener("blur", onClose);
    };
  });

  async function run(item: MenuItem) {
    if (item.disabled) return;
    onClose();
    await item.action?.();
  }
</script>

<div class="menu" bind:this={el} style:left="{pos?.left ?? x}px" style:top="{pos?.top ?? y}px" role="menu">
  {#each items as item, i (i)}
    {#if item.separator}
      <div class="sep"></div>
    {:else}
      <button class="item" class:danger={item.danger} disabled={item.disabled} role="menuitem" onclick={() => run(item)}>
        <span class="ic">{#if item.icon}<Icon name={item.icon} size={14} />{/if}</span>
        <span class="label">{item.label}</span>
        {#if item.hint}<span class="hint">{item.hint}</span>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .menu {
    position: fixed;
    z-index: 100;
    min-width: 210px;
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 4px;
    box-shadow: 0 12px 40px rgba(8, 9, 10, 0.6);
  }
  .item {
    width: 100%;
    background: transparent;
    border: none;
    justify-content: flex-start;
    padding: 6px 8px;
    border-radius: 6px;
  }
  .item:hover:not(:disabled) {
    background: var(--bg-3);
  }
  .item:hover:not(:disabled) .ic {
    color: var(--accent);
  }
  .item.danger:hover:not(:disabled) {
    background: var(--err-soft);
  }
  .item.danger .ic {
    color: var(--err);
  }
  .item.danger {
    color: var(--err);
  }
  .ic {
    width: 16px;
    display: inline-grid;
    place-items: center;
    color: var(--text-2);
  }
  .label {
    flex: 1;
    text-align: left;
  }
  .hint {
    color: var(--text-3);
    font: 10.5px var(--mono);
    margin-left: 16px;
  }
  .sep {
    height: 1px;
    background: var(--line);
    margin: 4px 6px;
  }
</style>
