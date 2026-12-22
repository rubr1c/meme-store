<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import { store, toast } from "./store.svelte";
  import { api, fileSrc, formatBytes, formatDuration, displayName, type ItemDetail } from "./api";

  let { onClose }: { onClose: () => void } = $props();

  let groups = $state<number[][]>([]);
  let index = $state(0);
  let items = $state<ItemDetail[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let changed = false;

  let group = $derived(groups[index]);
  /** The one to keep if in doubt: most pixels, then the one already on Discord, then the bigger file. */
  /** Shown as "Best quality" only when it really is better than another copy. */
  let best = $derived.by(() => {
    const score = (d: ItemDetail) => [(d.width ?? 0) * (d.height ?? 0), d.discord.length ? 1 : 0, d.size];
    const cmp = (x: ItemDetail, y: ItemDetail) => {
      const [a, b] = [score(x), score(y)];
      const i = a.findIndex((v, k) => v !== b[k]);
      return i < 0 ? 0 : a[i] - b[i];
    };
    let top: ItemDetail | undefined;
    for (const d of items) if (!top || cmp(d, top) > 0) top = d;
    return top && items.some((d) => cmp(top!, d) > 0) ? top.id : undefined;
  });

  async function show(i: number) {
    index = i;
    items = [];
    if (!groups[i]) return;
    const loaded = await Promise.all(groups[i].map((id) => api.getItem(id).catch(() => null)));
    items = loaded.filter((d): d is ItemDetail => d != null);
    // A meme deleted meanwhile can leave a "group" of one: move on.
    if (items.length < 2) next();
  }

  function next() {
    if (index + 1 < groups.length) show(index + 1);
    else {
      index = groups.length;
      items = [];
    }
  }

  async function keep(id: number) {
    if (busy) return;
    busy = true;
    try {
      await api.mergeDuplicates(id, items.map((d) => d.id).filter((x) => x !== id));
      changed = true;
      next();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      busy = false;
    }
  }

  async function notDuplicates() {
    if (busy || !group) return;
    busy = true;
    try {
      await api.markNotDuplicates(group);
      changed = true;
      next();
    } finally {
      busy = false;
    }
  }

  function close() {
    if (changed) store.refreshAll();
    onClose();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") close();
    else if (e.key === "ArrowRight" || e.key.toLowerCase() === "s") next();
    else if (/^[1-9]$/.test(e.key) && items[Number(e.key) - 1]) keep(items[Number(e.key) - 1].id);
  }

  function where(d: ItemDetail) {
    if (!d.folders.length) return "No folder";
    const names = d.folders.map((f) => f.name);
    return names.length > 2 ? `${names.slice(0, 2).join(", ")} +${names.length - 2}` : names.join(", ");
  }

  onMount(async () => {
    groups = await api.duplicateGroups();
    store.duplicates = groups;
    loading = false;
    await show(0);
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && close()}>
  <div class="dialog" role="dialog" aria-label="Duplicates">
    <header>
      <h3>Duplicates</h3>
      {#if group}<span class="faint">{index + 1} of {groups.length}</span>{/if}
      <span class="grow"></span>
      <button class="ghost icon" onclick={close} aria-label="Close"><Icon name="x" size={16} /></button>
    </header>

    {#if loading}
      <p class="empty faint">Looking for duplicates…</p>
    {:else if !group}
      <div class="empty">
        <Icon name="check" size={22} />
        <p>{groups.length ? "That's all of them." : "No duplicates found."}</p>
        <button onclick={close}>Done</button>
      </div>
    {:else}
      <p class="lead faint">These look like the same meme. Keep one: the others go to the trash, and their folders, tags and Discord link move to it.</p>
      <div class="cards">
        {#each items as d, i (d.id)}
          <div class="card" class:best={d.id === best}>
            <div class="media">
              {#if d.kind === "gif"}
                <img src={fileSrc(d.media_path)} alt="" draggable="false" />
              {:else}
                <img src={fileSrc(d.thumb_path ?? d.media_path)} alt="" draggable="false" />
              {/if}
              {#if d.kind === "video"}<span class="badge"><Icon name="video" size={11} />{formatDuration(d.duration_ms)}</span>{/if}
            </div>
            <div class="facts">
              <div class="name" title={displayName(d)}>{displayName(d)}</div>
              <div class="faint">{d.width && d.height ? `${d.width}×${d.height} · ` : ""}{formatBytes(d.size)}</div>
              <div class="faint">{where(d)}{d.tags.length ? ` · ${d.tags.length} tag${d.tags.length > 1 ? "s" : ""}` : ""}</div>
              <div class="chips">
                {#if d.id === best}<span class="chip accent">Best quality</span>{/if}
                {#if d.discord.length}<span class="chip">On Discord</span>{/if}
              </div>
            </div>
            <button class:primary={d.id === best} disabled={busy} onclick={() => keep(d.id)} title="Keep this one ({i + 1})">Keep this</button>
          </div>
        {/each}
      </div>
      <footer>
        <button class="ghost" disabled={busy} onclick={notDuplicates}>Not duplicates</button>
        <button class="ghost" disabled={busy} onclick={next}>Skip</button>
      </footer>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: var(--scrim);
    display: grid;
    place-items: center;
    z-index: 120;
  }
  .dialog {
    width: min(860px, calc(100vw - 48px));
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 14px 18px 16px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  h3 {
    margin: 0;
  }
  .grow {
    flex: 1;
  }
  .lead {
    margin: 6px 0 14px;
    font-size: 12.5px;
  }
  .cards {
    display: flex;
    gap: 12px;
    overflow-x: auto;
    padding-bottom: 4px;
  }
  .card {
    flex: 1 0 240px;
    max-width: 380px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg);
  }
  .card.best {
    border-color: var(--accent-line);
  }
  .media {
    position: relative;
    height: 260px;
    display: grid;
    place-items: center;
    background: #0b0c0d;
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .media img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }
  .badge {
    position: absolute;
    left: 6px;
    bottom: 6px;
    display: flex;
    align-items: center;
    gap: 3px;
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--bg) 80%, transparent);
    font-size: 11px;
  }
  .facts {
    display: grid;
    gap: 3px;
    font-size: 12px;
    min-height: 74px;
  }
  .name {
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .chips {
    display: flex;
    gap: 4px;
    margin-top: 2px;
  }
  .chip {
    font-size: 11px;
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    background: var(--bg-2);
    color: var(--text-2);
  }
  .chip.accent {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  footer {
    display: flex;
    gap: 8px;
    margin-top: 14px;
  }
  .empty {
    display: grid;
    justify-items: center;
    gap: 6px;
    padding: 40px 0 24px;
    color: var(--text-2);
  }
  .empty p {
    margin: 0;
  }
</style>
