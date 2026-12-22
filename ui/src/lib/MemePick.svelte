<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import { api, fileSrc, displayName, formatDuration, type ItemSummary } from "./api";
  import { sound } from "./sound.svelte";

  // Pick one meme of a kind out of the library: a picture to stitch on, a sticker, a sound.
  let {
    title,
    kinds,
    onPick,
    onClose,
    skip = [],
  }: {
    title: string;
    /** `type:` words of the search, e.g. ["image"] or ["audio"]. */
    kinds: string[];
    onPick: (it: ItemSummary) => void;
    onClose: () => void;
    /** Memes that are left out (the one being edited). */
    skip?: number[];
  } = $props();

  let query = $state("");
  let items = $state<ItemSummary[]>([]);
  let loading = $state(true);
  let active = $state(0);
  let input = $state<HTMLInputElement>();
  let run = 0;
  const sounds = $derived(kinds.includes("audio"));

  async function load() {
    const mine = ++run;
    loading = true;
    const found: ItemSummary[] = [];
    try {
      for (const k of kinds) {
        const r = await api.search({ query: `type:${k} ${query}`.trim(), folder_id: null, sort: query.trim() ? "auto" : "frecent", offset: 0, limit: 80 });
        found.push(...r.items);
      }
    } catch {
      /* an unfinished search word: show nothing */
    }
    if (mine !== run) return;
    items = found.filter((i) => !skip.includes(i.id));
    active = 0;
    loading = false;
  }
  let timer: ReturnType<typeof setTimeout>;
  $effect(() => {
    query;
    clearTimeout(timer);
    timer = setTimeout(load, 120);
  });
  onMount(() => {
    input?.focus();
    return () => sound.stop();
  });

  function pick(it: ItemSummary | undefined) {
    if (it) onPick(it);
  }
  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") onClose();
    else if (e.key === "Enter") pick(items[active]);
    else if (e.key === "ArrowDown" || e.key === "ArrowRight") active = Math.min(items.length - 1, active + 1);
    else if (e.key === "ArrowUp" || e.key === "ArrowLeft") active = Math.max(0, active - 1);
    else return;
    e.preventDefault();
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="modal-backdrop dialog" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && onClose()}>
  <div class="modal" role="dialog" aria-label={title}>
    <div class="modal-head">
      <h3>{title}</h3>
      <button class="ghost icon" onclick={onClose} aria-label="Close"><Icon name="x" /></button>
    </div>
    <div class="find">
      <Icon name="search" size={14} />
      <input type="text" bind:this={input} bind:value={query} placeholder="Search your memes" aria-label="Search your memes" />
    </div>
    <div class="modal-body list" class:sounds>
      {#each items as it, i (it.id)}
        {#if sounds}
          <div class="sound" class:on={i === active}>
            <button
              class="ghost icon"
              onclick={() => sound.toggle(it.id, fileSrc(it.media_path))}
              title={sound.id === it.id ? "Stop" : "Listen"}
              aria-label={sound.id === it.id ? "Stop" : "Listen"}
            >
              <Icon name={sound.id === it.id ? "pause" : "play"} size={13} fill />
            </button>
            <button class="ghost pickname" onclick={() => pick(it)} onpointerenter={() => (active = i)}>
              <span class="nm">{displayName(it)}</span>
              <span class="faint mono">{formatDuration(it.duration_ms)}</span>
            </button>
          </div>
        {:else}
          <button class="tile" class:on={i === active} onclick={() => pick(it)} onpointerenter={() => (active = i)} title={displayName(it)}>
            <img src={fileSrc(it.thumb_path ?? it.media_path)} alt={displayName(it)} loading="lazy" draggable="false" />
          </button>
        {/if}
      {:else}
        <p class="faint empty">{loading ? "Looking…" : query.trim() ? "Nothing found" : sounds ? "No sounds in your library yet" : "No pictures in your library yet"}</p>
      {/each}
    </div>
  </div>
</div>

<style>
  .modal {
    width: 640px;
  }
  .find {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 16px;
    color: var(--text-3);
    border-bottom: 1px solid var(--line);
  }
  .find input {
    flex: 1;
    border: none;
    background: transparent;
    padding: 4px 0;
    color: var(--text);
  }
  .list {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(104px, 1fr));
    gap: 8px;
    min-height: 220px;
    align-content: start;
  }
  .list.sounds {
    grid-template-columns: 1fr;
    gap: 2px;
  }
  .tile {
    padding: 0;
    aspect-ratio: 1;
    overflow: hidden;
    background: var(--bg);
    border-color: transparent;
  }
  .tile img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .tile.on {
    border-color: var(--accent);
    outline: 1px solid var(--accent);
  }
  .sound {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: 4px;
    border-radius: var(--radius);
  }
  .sound.on {
    background: var(--bg-2);
  }
  .pickname {
    justify-content: space-between;
    min-width: 0;
  }
  .pickname:hover:not(:disabled) {
    background: transparent;
  }
  .nm {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .empty {
    grid-column: 1 / -1;
    text-align: center;
    margin: 40px 0;
  }
</style>
