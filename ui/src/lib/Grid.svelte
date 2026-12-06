<script lang="ts">
  import Icon from "./Icon.svelte";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";
  import { store, actions } from "./store.svelte";
  import { fileSrc, formatDuration, displayName, type ItemSummary } from "./api";
  import { startDrag, wasDragging, dragState, dragLabel } from "./drag.svelte";
  import { api } from "./api";

  let { onImport }: { onImport: (dir: boolean) => void } = $props();

  const GAP = 8;
  const PAD = 14;

  let scroller: HTMLDivElement | undefined = $state();
  let width = $state(800);
  let height = $state(600);
  let scrollTop = $state(0);
  let hoverId = $state<number | null>(null);

  let cols = $derived(Math.max(1, Math.floor((width - PAD * 2 + GAP) / (store.tileSize + GAP))));
  let tile = $derived((width - PAD * 2 - GAP * (cols - 1)) / cols);
  let rowH = $derived(tile + GAP);
  let rows = $derived(Math.ceil(store.items.length / cols));
  let firstRow = $derived(Math.max(0, Math.floor((scrollTop - PAD) / rowH) - 2));
  let lastRow = $derived(Math.min(rows, Math.ceil((scrollTop + height) / rowH) + 2));
  let visible = $derived(store.items.slice(firstRow * cols, lastRow * cols).map((it, i) => ({ it, idx: firstRow * cols + i })));

  // Back to top when the result set changes (new search).
  let lastQueryKey = "";
  $effect(() => {
    const key = `${store.effectiveQuery}|${store.folderId}|${store.sort}`;
    if (key !== lastQueryKey) {
      lastQueryKey = key;
      if (scroller) scroller.scrollTop = 0;
    }
  });

  // Infinite scroll.
  $effect(() => {
    if (lastRow >= rows - 3 && store.items.length < store.total) store.loadMore();
  });

  // Keep the focused tile in view when moving with the keyboard.
  function ensureVisible(idx: number) {
    if (!scroller) return;
    const top = PAD + Math.floor(idx / cols) * rowH;
    if (top < scroller.scrollTop) scroller.scrollTop = top - GAP;
    else if (top + tile > scroller.scrollTop + height) scroller.scrollTop = top + tile - height + GAP;
  }

  function onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || store.viewerId != null) return;
    const moves: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -cols, ArrowDown: cols };
    const d = moves[e.key];
    if (d == null || !store.items.length) return;
    e.preventDefault();
    const cur = store.focusId == null ? -1 : store.indexOf(store.focusId);
    const next = Math.min(store.items.length - 1, Math.max(0, cur < 0 ? 0 : cur + d));
    const id = store.items[next].id;
    const ctrl = e.ctrlKey || e.metaKey;
    // Ctrl+arrows (or arrows in select mode) only move the focus; Ctrl+Space / Space then ticks it.
    if (e.shiftKey) store.select(id, ctrl || store.picking ? "range-add" : "range");
    else if (ctrl || store.picking) store.focusId = id;
    else store.select(id, "single");
    ensureVisible(next);
  }

  function onClick(e: MouseEvent, it: ItemSummary) {
    if (wasDragging()) return;
    const ctrl = e.ctrlKey || e.metaKey;
    if (e.shiftKey) store.select(it.id, ctrl || store.picking ? "range-add" : "range");
    else if (ctrl || store.picking) store.select(it.id, "toggle");
    else store.select(it.id, "single");
  }

  // The round tick box on a tile: adds or removes it without losing the rest, and turns on
  // select mode so the next plain clicks do the same.
  function onTick(e: MouseEvent, it: ItemSummary) {
    e.stopPropagation();
    store.startPicking(); // a meme already selected by a plain click stays part of the pick
    store.select(it.id, e.shiftKey ? "range-add" : "toggle");
  }

  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  function onContext(e: MouseEvent, it: ItemSummary) {
    e.preventDefault();
    // In select mode, right-clicking an unticked meme acts on it alone and keeps the pick.
    if (!store.selected.has(it.id) && !store.picking) store.select(it.id);
    const ids = store.targetIds(it.id);
    const many = ids.length > 1;
    const isText = it.kind === "text";
    const here = store.folderId;
    const items: MenuItem[] = [
      { label: "Open", icon: "eye", hint: "Enter", disabled: many, action: () => { store.viewerId = it.id; } },
      { separator: true },
      ...(isText
        ? [{ label: "Copy text", icon: "copy", hint: "Ctrl+C", action: () => actions.copyText(it.id) }]
        : [
            { label: many ? `Copy ${ids.length} files` : "Copy file", icon: "copy", hint: "Ctrl+C", action: () => actions.copyFiles(ids) },
            ...(many ? [] : [{ label: "Copy image", icon: "image", hint: "Ctrl+Shift+C", action: () => actions.copyImage(it.id) }]),
            { label: many ? "Copy Discord links" : "Copy Discord link", icon: "link", hint: "L", action: () => actions.copyDiscordLinks(ids) },
          ]),
      { separator: true },
      { label: "Move to folder…", icon: "folder", hint: "M", action: () => actions.openPicker("move", ids) },
      { label: "Add to folders…", icon: "folder-plus", hint: "A", action: () => actions.openPicker("add", ids) },
      ...(here != null
        ? [{ label: `Remove from “${store.folderById.get(here)?.name ?? "folder"}”`, icon: "x", action: () => actions.removeFromFolder(ids, here) }]
        : []),
      { separator: true },
      { label: it.favorite ? "Unfavorite" : "Favorite", icon: "star", hint: "F", action: () => actions.toggleFavorite(ids) },
      { label: "Add tags…", icon: "tag", hint: "T", action: () => actions.addTags(ids) },
      { separator: true },
      ...(isText || many ? [] : [{ label: "Show in Explorer", icon: "external", action: () => api.revealItem(it.id) }]),
      { label: many ? `Delete ${ids.length}` : "Delete", icon: "trash", hint: "Del", danger: true, action: () => actions.remove(ids) },
    ];
    menu = { x: e.clientX, y: e.clientY, items };
  }

  function thumbFor(it: ItemSummary, hovering: boolean): string | undefined {
    if (hovering && it.kind === "gif") return fileSrc(it.media_path);
    if (it.thumb_path) return fileSrc(it.thumb_path);
    if (it.kind === "image" || it.kind === "gif") return fileSrc(it.media_path);
    return undefined;
  }

  let hoverTimer: ReturnType<typeof setTimeout> | undefined;
  function enter(id: number) {
    clearTimeout(hoverTimer);
    hoverTimer = setTimeout(() => (hoverId = id), 250);
  }
  function leave() {
    clearTimeout(hoverTimer);
    hoverId = null;
  }
</script>

<svelte:window onkeydown={onKey} />

<div
  class="scroller"
  bind:this={scroller}
  bind:clientWidth={width}
  bind:clientHeight={height}
  onscroll={() => (scrollTop = scroller!.scrollTop)}
  onclick={(e) => {
    // In select mode a stray click between tiles must not wipe the pick; Done / Esc end it.
    if (e.target === e.currentTarget && !store.picking) store.clearSelection();
  }}
  onkeydown={() => {}}
  role="presentation"
>
  {#if store.items.length === 0 && !store.loading}
    <div class="empty">
      {#if store.info?.stats.items === 0}
        <div class="big">Your meme vault is empty</div>
        <p class="muted">Drag files or folders here, or import them. Subfolders become folders in the app.</p>
        <div class="row">
          <button class="primary" onclick={() => onImport(false)}><Icon name="upload" />Import files</button>
          <button onclick={() => onImport(true)}><Icon name="folder-plus" />Import a folder</button>
        </div>
      {:else}
        {#if store.folderId != null && !store.effectiveQuery}
          <div class="big">This folder is empty</div>
          <p class="muted">Drag memes onto it in the sidebar, or right-click memes → Move to folder / Add to folders.</p>
        {:else}
          <div class="big">No memes match</div>
          <p class="muted">Try fewer words, or remove a filter.</p>
        {/if}
      {/if}
    </div>
  {/if}

  <div class="canvas" class:picking={store.picking} style:height="{rows * rowH + PAD * 2}px">
    {#each visible as { it, idx } (it.id)}
      {@const x = PAD + (idx % cols) * (tile + GAP)}
      {@const y = PAD + Math.floor(idx / cols) * rowH}
      {@const hovering = hoverId === it.id}
      {@const src = thumbFor(it, hovering)}
      <div
        class="tile"
        class:selected={store.selected.has(it.id)}
        class:focused={store.focusId === it.id}
        class:dragging={dragState.active && dragState.kind === "items" && dragState.ids.includes(it.id)}
        style:transform="translate({x}px, {y}px)"
        style:width="{tile}px"
        style:height="{tile}px"
        onclick={(e) => onClick(e, it)}
        ondblclick={() => (store.viewerId = it.id)}
        oncontextmenu={(e) => onContext(e, it)}
        onpointerdown={(e) => startDrag(e, it.id)}
        onpointerenter={() => enter(it.id)}
        onpointerleave={leave}
        onkeydown={(e) => e.key === "Enter" && (store.viewerId = it.id)}
        role="button"
        tabindex="-1"
        title={displayName(it)}
      >
        {#if it.kind === "text"}
          <div class="textcard">
            {#if it.title}<div class="tt">{it.title}</div>{/if}
            <div class="tb">{it.text_preview}</div>
          </div>
        {:else if hovering && it.kind === "video" && it.media_path}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video src={fileSrc(it.media_path)} poster={fileSrc(it.thumb_path)} autoplay muted loop playsinline></video>
        {:else if src}
          <img {src} alt="" loading="lazy" decoding="async" draggable="false" />
        {:else}
          <div class="placeholder"><Icon name={it.kind === "video" ? "video" : "image"} size={28} /></div>
        {/if}

        <div class="badges">
          {#if it.kind === "gif"}<span class="badge">GIF</span>{/if}
          {#if it.kind === "video"}<span class="badge"><Icon name="video" size={11} />{formatDuration(it.duration_ms)}</span>{/if}
          {#if it.on_discord}<span class="badge discord" title="Also on Discord"><Icon name="discord" size={11} /></span>{/if}
        </div>
        <!-- Quick copy on hover: no need to select the meme first. Acts on this meme only. -->
        <div class="quick" onpointerdown={(e) => e.stopPropagation()} ondblclick={(e) => e.stopPropagation()} role="toolbar" tabindex="-1">
          {#if it.kind === "text"}
            <button onclick={(e) => { e.stopPropagation(); actions.copyText(it.id); }} title="Copy text"><Icon name="copy" size={13} />Copy</button>
          {:else}
            <button onclick={(e) => { e.stopPropagation(); actions.copyFiles([it.id]); }} title="Copy the file (Ctrl+V in Discord attaches it)"><Icon name="copy" size={13} />Copy</button>
            {#if it.kind === "image"}
              <button class="icon" onclick={(e) => { e.stopPropagation(); actions.copyImage(it.id); }} title="Copy as an image (pastes into anything)" aria-label="Copy image"><Icon name="image" size={13} /></button>
            {/if}
            <button class="icon" onclick={(e) => { e.stopPropagation(); actions.copyDiscordLinks([it.id]); }} title="Copy Discord link (no upload)" aria-label="Copy Discord link"><Icon name="link" size={13} /></button>
          {/if}
        </div>
        {#if it.favorite}<span class="fav"><Icon name="star" size={14} fill /></span>{/if}
        <button
          class="tick"
          class:on={store.selected.has(it.id)}
          onclick={(e) => onTick(e, it)}
          onpointerdown={(e) => e.stopPropagation()}
          ondblclick={(e) => e.stopPropagation()}
          tabindex="-1"
          title={store.selected.has(it.id) ? "Untick (keeps the others)" : "Tick to select more than one (Shift: everything up to here)"}
          aria-label={store.selected.has(it.id) ? "Untick" : "Tick"}
        ><Icon name="check" size={12} /></button>
      </div>
    {/each}
  </div>
</div>

{#if dragState.active}
  <div class="drag-ghost" class:idle={dragState.overFolder == null} style:left="{dragState.x + 14}px" style:top="{dragState.y + 10}px">
    {dragLabel()}
  </div>
{/if}

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => (menu = null)} />
{/if}

<style>
  .scroller {
    position: absolute;
    inset: 0;
    overflow-y: auto;
    overflow-x: hidden;
  }
  .canvas {
    position: relative;
    pointer-events: none;
  }
  .tile {
    pointer-events: auto;
    position: absolute;
    left: 0;
    top: 0;
    border-radius: var(--radius);
    overflow: hidden;
    background: var(--bg-2);
    cursor: pointer;
    outline: 2px solid transparent;
    outline-offset: 2px;
    transition: outline-color 0.08s;
  }
  .tile:hover {
    outline-color: var(--line);
  }
  .tile.selected {
    outline-color: var(--accent);
  }
  .tile.focused:not(.selected) {
    outline-color: var(--text-3);
  }
  .tile.dragging {
    opacity: 0.4;
  }
  .tile img,
  .tile video {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
    background: #111114;
  }
  .placeholder {
    width: 100%;
    height: 100%;
    display: grid;
    place-items: center;
    color: var(--text-3);
  }
  .textcard {
    height: 100%;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: linear-gradient(160deg, #22202c, #1a1a21);
    overflow: hidden;
  }
  .tt {
    font-weight: 700;
    font-size: 13px;
  }
  .tb {
    color: var(--text-2);
    font-size: 12px;
    white-space: pre-wrap;
    overflow: hidden;
    -webkit-mask-image: linear-gradient(to bottom, black 70%, transparent);
    mask-image: linear-gradient(to bottom, black 70%, transparent);
  }
  .badges {
    position: absolute;
    left: 6px;
    bottom: 6px;
    display: flex;
    gap: 4px;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-size: 10px;
    font-weight: 700;
    padding: 2px 5px;
    border-radius: 5px;
    background: rgba(0, 0, 0, 0.7);
    color: white;
  }
  .badge.discord {
    background: var(--discord);
  }
  .fav {
    position: absolute;
    top: 6px;
    right: 6px;
    color: #fbbf24;
    filter: drop-shadow(0 1px 2px black);
  }
  /* Round tick box, top-left: shows on hover, on every tile in select mode, and on ticked ones. */
  .tick {
    position: absolute;
    top: 6px;
    left: 6px;
    width: 22px;
    height: 22px;
    padding: 0;
    border-radius: 50%;
    border: 2px solid rgba(255, 255, 255, 0.85);
    background: rgba(0, 0, 0, 0.45);
    color: transparent;
    display: grid;
    place-items: center;
    opacity: 0;
    transition: opacity 0.1s, background 0.1s;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.5);
  }
  .tile:hover .tick,
  .picking .tick {
    opacity: 1;
  }
  .tick:hover {
    background: rgba(0, 0, 0, 0.7);
    color: rgba(255, 255, 255, 0.6);
  }
  .tick.on {
    opacity: 1;
    background: var(--accent);
    border-color: var(--accent);
    color: white;
  }
  /* Hover copy buttons, bottom-right (the badges are bottom-left). */
  .quick {
    position: absolute;
    right: 6px;
    bottom: 6px;
    display: flex;
    gap: 4px;
    opacity: 0;
    transform: translateY(3px);
    transition: opacity 0.1s, transform 0.1s;
    pointer-events: none;
  }
  .tile:hover .quick {
    opacity: 1;
    transform: none;
    pointer-events: auto;
  }
  .quick button {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 26px;
    padding: 0 9px;
    font-size: 12px;
    font-weight: 600;
    border-radius: 7px;
    border: 1px solid rgba(255, 255, 255, 0.15);
    background: rgba(15, 15, 20, 0.85);
    color: white;
    backdrop-filter: blur(4px);
    box-shadow: 0 2px 6px rgba(0, 0, 0, 0.4);
  }
  .quick button.icon {
    width: 26px;
    padding: 0;
    justify-content: center;
  }
  .quick button:hover {
    background: var(--accent);
    border-color: var(--accent);
  }
  .picking .textcard,
  .tile.selected .textcard {
    padding-top: 34px;
  }
  .picking .tile:not(.selected) img,
  .picking .tile:not(.selected) video {
    opacity: 0.85;
  }
  .empty {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 6px;
    text-align: center;
    padding: 40px;
  }
  .empty .big {
    font-size: 20px;
    font-weight: 700;
  }
  .empty .row {
    display: flex;
    gap: 8px;
    margin-top: 8px;
  }
  .drag-ghost {
    position: fixed;
    z-index: 90;
    pointer-events: none;
    background: var(--accent);
    color: white;
    padding: 5px 10px;
    border-radius: 8px;
    font-size: 12px;
    font-weight: 600;
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.4);
  }
  .drag-ghost.idle {
    background: var(--bg-3);
    color: var(--text-2);
    border: 1px solid var(--line);
  }
</style>
