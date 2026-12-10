<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";
  import type { ItemTag } from "./api";

  let {
    id,
    tags,
    onAdd,
    onRemove,
    showChips = true,
    autofocus = false,
    placeholder,
    onEmptyEnter,
  }: {
    id: string;
    tags: ItemTag[];
    onAdd: (names: string[]) => void;
    onRemove: (name: string) => void;
    /** Show the tags as chips inside the box (off when the caller shows them itself). */
    showChips?: boolean;
    autofocus?: boolean;
    placeholder?: string;
    /** Enter with nothing typed (e.g. "done" in the tag editor). */
    onEmptyEnter?: () => void;
  } = $props();

  let inputEl: HTMLInputElement | undefined = $state();
  $effect(() => {
    if (autofocus) inputEl?.focus();
  });

  let value = $state("");
  let active = $state(0);
  let focused = $state(false);

  let suggestions = $derived.by(() => {
    const v = value.trim().toLowerCase().replace(/^#/, "");
    if (!v) return [];
    const have = new Set(tags.map((t) => t.name));
    return store.tags.filter((t) => t.name.includes(v) && !have.has(t.name)).slice(0, 8);
  });

  function commit(name?: string) {
    const raw = name ?? value;
    const names = raw.split(",").map((s) => s.trim()).filter(Boolean);
    if (names.length) onAdd(names);
    value = "";
    active = 0;
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Enter" && !value.trim() && onEmptyEnter) {
      e.preventDefault();
      onEmptyEnter();
    } else if (e.key === "Enter" || e.key === ",") {
      e.preventDefault();
      if (suggestions.length && active > 0) commit(suggestions[active - 1].name);
      else commit();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      active = Math.min(suggestions.length, active + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === "Tab" && suggestions.length) {
      e.preventDefault();
      commit(suggestions[Math.max(0, active - 1)].name);
    } else if (e.key === "Backspace" && !value && tags.length && showChips) {
      const last = tags[tags.length - 1];
      onRemove(last.name);
    }
  }
</script>

<div class="box" class:focused>
  {#each showChips ? tags : [] as t (t.name)}
    <span class="chip">
      <button class="name" onclick={() => store.setQuery(t.name.includes(" ") ? `tag:"${t.name}"` : `tag:${t.name}`)}>{t.name}</button>
      <button class="x" title="Remove" onclick={() => onRemove(t.name)}><Icon name="x" size={11} /></button>
    </span>
  {/each}
  <div class="inputwrap">
    <input
      {id}
      bind:this={inputEl}
      type="text"
      placeholder={placeholder ?? (tags.length && showChips ? "Add…" : "Add tags (Enter or comma)")}
      bind:value
      onkeydown={onKey}
      onfocus={() => (focused = true)}
      onblur={() => setTimeout(() => (focused = false), 120)}
      autocomplete="off"
      spellcheck="false"
    />
    {#if focused && suggestions.length}
      <div class="sugg">
        {#each suggestions as s, i (s.id)}
          <button class:active={active === i + 1} onmousedown={(e) => { e.preventDefault(); commit(s.name); }}>
            {s.name}<span class="faint">{s.count}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .box {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 5px;
  }
  .box.focused {
    border-color: var(--accent-line);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    background: var(--bg-3);
    border: 1px solid var(--line-strong);
    color: var(--text);
    border-radius: var(--radius-sm);
    padding: 0 2px 0 8px;
    font-size: 12px;
  }
  .chip::before {
    content: "#";
    font-family: var(--mono);
    color: var(--accent);
    margin-right: 2px;
    opacity: 0.8;
  }
  .chip button {
    background: none;
    border: none;
    padding: 1px 2px;
    border-radius: var(--radius-sm);
  }
  .chip .x {
    opacity: 0.6;
    padding: 3px;
  }
  .chip .x:hover:not(:disabled) {
    opacity: 1;
    background: var(--err-soft);
    color: var(--err);
  }
  .inputwrap {
    position: relative;
    flex: 1;
    min-width: 90px;
  }
  input {
    width: 100%;
    border: none !important;
    background: transparent;
    box-shadow: none !important;
    padding: 3px 4px;
  }
  .sugg {
    position: absolute;
    top: 100%;
    left: 0;
    right: 0;
    z-index: 20;
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 4px;
    margin-top: 4px;
    box-shadow: 0 10px 30px rgba(8, 9, 10, 0.6);
  }
  .sugg button {
    width: 100%;
    justify-content: space-between;
    background: transparent;
    border: none;
    padding: 4px 8px;
  }
  .sugg button.active,
  .sugg button:hover {
    background: var(--bg-3);
  }
</style>
