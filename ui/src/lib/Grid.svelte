<script lang="ts">
  import Icon from "./Icon.svelte";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";
  import { store, actions } from "./store.svelte";
  import { fileSrc, formatDuration, displayName, type ItemSummary } from "./api";
  import { startDrag, wasDragging, dragState, dragLabel } from "./drag.svelte";
  import { sound } from "./sound.svelte";
  import { api } from "./api";

  let { onImport }: { onImport: (dir: boolean) => void } = $props();

  const GAP = 10;
  const PAD = 16;

  let scroller: HTMLDivElement | undefined = $state();
  let width = $state(800);
  let height = $state(600);
  let scrollTop = $state(0);
  let hoverId = $state<number | null>(null);

  type Box = { x: number; y: number; w: number; h: number };
  type Row = { y: number; h: number; start: number; end: number };

  // Squares: a fixed grid. Rows: each meme keeps its shape, rows fill the width (row height
  // around the tile size), like a photo album.
  // Not passive: Ctrl+scroll changes the size of the memes instead of scrolling.
  $effect(() => {
    const el = scroller;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      store.setTileSize(store.tileSize + (e.deltaY < 0 ? 20 : -20));
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });

  let cols = $derived(Math.max(1, Math.floor((width - PAD * 2 + GAP) / (store.tileSize + GAP))));
  let tile = $derived((width - PAD * 2 - GAP * (cols - 1)) / cols);
  let rowH = $derived(tile + GAP);

  /** Width / height, kept within limits so very long screenshots stay usable. */
  function aspect(it: ItemSummary): number {
    if (it.kind === "audio") return 16 / 9; // the shape of its waveform picture
    if (!it.width || !it.height) return 1;
    return Math.min(3, Math.max(0.42, it.width / it.height));
  }

  let flow = $derived.by(() => {
    if (store.layout !== "rows") return null;
    const avail = Math.max(100, width - PAD * 2);
    const target = store.tileSize;
    const boxes: Box[] = new Array(store.items.length);
    const rows: Row[] = [];
    let y = PAD;
    let start = 0;
    let sum = 0;
    const place = (end: number, h: number) => {
      let x = PAD;
      for (let i = start; i < end; i++) {
        const w = aspect(store.items[i]) * h;
        boxes[i] = { x, y, w, h };
        x += w + GAP;
      }
      rows.push({ y, h, start, end });
      y += h + GAP;
      start = end;
      sum = 0;
    };
    for (let i = 0; i < store.items.length; i++) {
      sum += aspect(store.items[i]);
      const n = i - start + 1;
      if (sum * target + GAP * (n - 1) >= avail) place(i + 1, (avail - GAP * (n - 1)) / sum);
    }
    if (start < store.items.length) place(store.items.length, target);
    return { boxes, rows, height: y - GAP + PAD };
  });

  function box(idx: number): Box {
    if (flow) return flow.boxes[idx];
    return { x: PAD + (idx % cols) * (tile + GAP), y: PAD + Math.floor(idx / cols) * rowH, w: tile, h: tile };
  }

  let canvasHeight = $derived(flow ? flow.height : Math.ceil(store.items.length / cols) * rowH + PAD * 2);

  /** First and last+1 item index on screen (plus a margin). */
  let range = $derived.by(() => {
    const top = scrollTop - 400;
    const bottom = scrollTop + height + 400;
    if (flow) {
      const rows = flow.rows;
      let lo = 0;
      let hi = rows.length;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (rows[mid].y + rows[mid].h < top) lo = mid + 1;
        else hi = mid;
      }
      let last = lo;
      while (last < rows.length && rows[last].y <= bottom) last++;
      return { first: rows[lo]?.start ?? 0, end: rows[last - 1]?.end ?? 0 };
    }
    const firstRow = Math.max(0, Math.floor((top - PAD) / rowH));
    const lastRow = Math.ceil((bottom - PAD) / rowH);
    return { first: firstRow * cols, end: Math.min(store.items.length, lastRow * cols) };
  });
  let visible = $derived(store.items.slice(range.first, range.end).map((it, i) => ({ it, idx: range.first + i })));

  // Back to top when the result set changes (new search).
  let lastQueryKey = "";
  $effect(() => {
    const key = `${store.effectiveQuery}|${store.folderId}|${store.sort}`;
    if (key !== lastQueryKey) {
      lastQueryKey = key;
      if (scroller) scroller.scrollTop = 0;
    }
  });

  $effect(() => {
    store.scrollToTop = () => scroller?.scrollTo({ top: 0 });
    return () => (store.scrollToTop = null);
  });

  // Infinite scroll: load more when the end of what's loaded comes near.
  $effect(() => {
    if (scrollTop + height * 2.5 >= canvasHeight && store.items.length < store.total) store.loadMore();
  });

  // Keep the focused tile in view when moving with the keyboard.
  function ensureVisible(idx: number) {
    if (!scroller) return;
    const b = box(idx);
    if (!b) return;
    if (b.y < scroller.scrollTop) scroller.scrollTop = b.y - GAP;
    else if (b.y + b.h > scroller.scrollTop + height) scroller.scrollTop = b.y + b.h - height + GAP;
  }

  /** The tile above or below: in rows, the one closest to straight up/down. */
  function vertical(cur: number, dir: 1 | -1): number {
    if (!flow) return cur + dir * cols;
    const rows = flow.rows;
    const r = rows.findIndex((row) => cur >= row.start && cur < row.end);
    const target = rows[r + dir];
    if (!target) return cur;
    const b = flow.boxes[cur];
    const mid = b.x + b.w / 2;
    let best = target.start;
    for (let i = target.start; i < target.end; i++) {
      const c = flow.boxes[i];
      if (Math.abs(c.x + c.w / 2 - mid) < Math.abs(flow.boxes[best].x + flow.boxes[best].w / 2 - mid)) best = i;
    }
    return best;
  }

  function onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || store.viewerId != null) return;
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key) || !store.items.length) return;
    e.preventDefault();
    const cur = store.focusId == null ? -1 : store.indexOf(store.focusId);
    let to = cur + (e.key === "ArrowLeft" ? -1 : 1);
    if (e.key === "ArrowUp") to = vertical(cur, -1);
    if (e.key === "ArrowDown") to = vertical(cur, 1);
    const next = Math.min(store.items.length - 1, Math.max(0, cur < 0 ? 0 : to));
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
    const isSound = it.kind === "audio";
    const here = store.folderId;
    const items: MenuItem[] = [
      { label: "Open", icon: "eye", hint: "Enter", disabled: many, action: () => { store.viewerId = it.id; } },
      ...(store.visionReady && !many && !isText && !isSound ? [{ label: "More like this", icon: "search", action: () => store.moreLike(it) }] : []),
      { separator: true },
      ...(isText
        ? [{ label: "Copy text", icon: "copy", hint: "Ctrl+C", action: () => actions.copyText(it.id) }]
        : [
            { label: many ? `Copy ${ids.length}` : "Copy", icon: "copy", hint: "Ctrl+C", action: () => actions.copyFiles(ids) },
            { label: many ? "Copy Discord links" : "Copy Discord link", icon: "link", hint: "L", action: () => actions.copyDiscordLinks(ids) },
            ...(many || isSound
              ? []
              : [{ label: it.kind === "video" ? "Copy picture (a frame)" : "Copy as picture", icon: "image", hint: "Ctrl+Shift+C", action: () => actions.copyImage(it.id) }]),
            ...(!many && (it.kind === "gif" || it.kind === "video") ? [{ label: it.kind === "gif" ? "Copy for WhatsApp" : "Copy as a GIF for WhatsApp", icon: "gif", action: () => actions.copyGifMp4(it.id) }] : []),
            ...(!many && store.tooBigForDiscord(it)
              ? [{ label: `Copy for Discord (shrink to ${store.discordMb} MB)`, icon: "discord", action: () => actions.copyForDiscord(it.id) }]
              : []),
            ...(store.view !== "trash" && store.canEdit(ids)
              ? [{ label: many ? "Stitch together…" : it.kind === "gif" ? "Edit GIF…" : it.kind === "video" ? "Edit video…" : "Edit picture…", icon: it.kind === "image" ? "crop" : "scissors", hint: "E", action: () => { actions.edit(ids); } }]
              : []),
            ...(!many && (it.kind === "gif" || it.kind === "video") && store.view !== "trash"
              ? [{ label: "Add text…", icon: "type", hint: "C", action: () => { store.textId = it.id; } }]
              : []),
          ]),
      { separator: true },
      { label: "Move to folder…", icon: "folder", hint: "M", action: () => actions.openPicker("move", ids) },
      { label: "Add to folders…", icon: "folder-plus", hint: "A", action: () => actions.openPicker("add", ids) },
      ...(here != null
        ? [{ label: `Remove from “${store.folderById.get(here)?.name ?? "folder"}”`, icon: "x", action: () => actions.removeFromFolder(ids, here) }]
        : []),
      { separator: true },
      { label: it.favorite ? "Unfavorite" : "Favorite", icon: "star", hint: "F", action: () => actions.toggleFavorite(ids) },
      { label: it.pinned ? "Unpin from the picker" : "Pin in the picker", icon: "pin", hint: "P", action: () => actions.togglePin(ids) },
      { label: "Add tags…", icon: "tag", hint: "T", action: () => actions.addTags(ids) },
      { separator: true },
      ...(isText || many ? [] : [{ label: "Show in Explorer", icon: "external", action: () => api.revealItem(it.id) }]),
      ...(store.view === "trash"
        ? [
            { label: many ? `Restore ${ids.length}` : "Restore", icon: "refresh", action: () => actions.restore(ids) },
            { label: many ? `Delete ${ids.length} for good` : "Delete for good", icon: "trash", hint: "Del", danger: true, action: () => actions.deleteForever(ids) },
          ]
        : [{ label: many ? `Move ${ids.length} to trash` : "Move to trash", icon: "trash", hint: "Del", danger: true, action: () => actions.remove(ids) }]),
    ];
    // In the trash only copying, restoring and deleting make sense.
    const shown =
      store.view === "trash"
        ? items
            .filter((m) => m.separator || !["folder", "folder-plus", "x", "star", "pin", "tag"].includes(m.icon ?? ""))
            .filter((m, i, all) => !(m.separator && (i === 0 || all[i - 1].separator)))
        : items;
    menu = { x: e.clientX, y: e.clientY, items: shown };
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
  onscroll={() => {
    scrollTop = scroller!.scrollTop;
    const away = scrollTop > 80;
    if (away !== store.scrolled) {
      store.scrolled = away;
      // Back at the top: what was waiting behind the "new memes" button just shows.
      if (!away && (store.pendingNew || store.pendingChange)) store.showPending();
    }
  }}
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
        <p class="muted">Drag files or folders here, or import them. Subfolders become folders in the app. Ctrl+V pastes copied files, pictures or links (X, TikTok…).</p>
        <div class="row">
          <button class="primary" onclick={() => onImport(false)}><Icon name="upload" />Import files</button>
          <button onclick={() => onImport(true)}><Icon name="folder-plus" />Import a folder</button>
        </div>
      {:else}
        {#if store.folderId != null && !store.effectiveQuery}
          <div class="big">This folder is empty</div>
          <p class="muted">Drag memes onto it in the sidebar, or right-click memes → Move to folder / Add to folders.</p>
        {:else if store.view === "trash" && !store.kind && !store.query.trim()}
          <div class="big">The trash is empty</div>
          <p class="muted">Deleted memes wait here for 30 days, so you can restore them.</p>
        {:else if store.like}
          <div class="big">Nothing else looks like it</div>
          <p class="muted">{store.vision && store.vision.known < store.vision.total ? "Meme Store is still looking at your memes: try again in a bit." : "No other meme is close to this one."}</p>
        {:else if store.look && store.visionReady}
          <div class="big">No meme shows that</div>
          <p class="muted">{store.vision && store.vision.known < store.vision.total ? "Meme Store is still looking at your memes: try again in a bit." : "Try other words, or search the words on the memes instead."}</p>
        {:else}
          <div class="big">No memes match</div>
          <p class="muted">Try fewer words, or remove a filter.</p>
        {/if}
      {/if}
    </div>
  {/if}

  <div class="canvas" class:picking={store.picking} class:rows={store.layout === "rows"} style:height="{canvasHeight}px">
    {#each visible as { it, idx } (it.id)}
      {@const b = box(idx)}
      {@const hovering = hoverId === it.id}
      {@const src = thumbFor(it, hovering)}
      <div
        class="tile"
        class:selected={store.selected.has(it.id)}
        class:focused={store.focusId === it.id}
        class:dragging={dragState.active && dragState.kind === "items" && dragState.ids.includes(it.id)}
        style:transform="translate({b.x}px, {b.y}px)"
        style:width="{b.w}px"
        style:height="{b.h}px"
        onclick={(e) => onClick(e, it)}
        ondblclick={() => {
          // A picture opens ready to edit; everything else is watched or read first.
          if (it.kind !== "image" || store.view === "trash" || !actions.edit([it.id])) store.viewerId = it.id;
        }}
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
          <img {src} alt="" loading="lazy" decoding="async" draggable="false" class:wave={it.kind === "audio"} />
        {:else}
          <div class="placeholder"><Icon name={it.kind === "video" ? "video" : it.kind === "audio" ? "volume" : "image"} size={28} /></div>
        {/if}
        {#if it.kind === "audio"}
          {@const playing = sound.id === it.id}
          <!-- Plays here, without opening it. -->
          <button
            class="play"
            class:on={playing}
            onclick={(e) => { e.stopPropagation(); sound.toggle(it.id, fileSrc(it.media_path)); }}
            onpointerdown={(e) => e.stopPropagation()}
            ondblclick={(e) => e.stopPropagation()}
            tabindex="-1"
            title={playing ? "Stop" : "Play"}
            aria-label={playing ? "Stop" : "Play"}
          ><Icon name={playing ? "pause" : "play"} size={16} fill /></button>
          {#if playing}<span class="played" style:width="{sound.progress * 100}%"></span>{/if}
          <!-- A waveform doesn't say which sound it is: its name does. -->
          <span class="sname"><span>{displayName(it)}</span></span>
        {/if}

        <div class="badges">
          {#if it.kind === "gif"}<span class="badge">GIF</span>{/if}
          {#if it.kind === "video"}<span class="badge"><Icon name="video" size={11} />{formatDuration(it.duration_ms)}</span>{/if}
          {#if it.kind === "audio"}<span class="badge"><Icon name="volume" size={11} />{formatDuration(it.duration_ms)}</span>{/if}
          {#if it.on_discord}<span class="badge discord" title="Also on Discord"><Icon name="discord" size={11} /></span>{/if}
        </div>
        <!-- Quick copy on hover: no need to select the meme first. Acts on this meme only. -->
        <div class="quick" onpointerdown={(e) => e.stopPropagation()} ondblclick={(e) => e.stopPropagation()} role="toolbar" tabindex="-1">
          {#if it.kind === "text"}
            <button class="icon" onclick={(e) => { e.stopPropagation(); actions.copyText(it.id); }} title="Copy text" aria-label="Copy text"><Icon name="copy" size={13} /></button>
          {:else}
            <button class="icon" onclick={(e) => { e.stopPropagation(); actions.copyFiles([it.id]); }} title="Copy (Ctrl+V in Discord attaches it)" aria-label="Copy"><Icon name="copy" size={13} /></button>
            <button class="icon" onclick={(e) => { e.stopPropagation(); actions.copyDiscordLinks([it.id]); }} title="Copy Discord link (no upload)" aria-label="Copy Discord link"><Icon name="link" size={13} /></button>
          {/if}
        </div>
        {#if it.favorite || it.pinned}
          <span class="marks">
            {#if it.pinned}<span class="fav" title="Pinned in the quick picker"><Icon name="pin" size={13} /></span>{/if}
            {#if it.favorite}<span class="fav"><Icon name="star" size={14} fill /></span>{/if}
          </span>
        {/if}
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

{#if store.pendingNew || store.pendingChange}
  <button class="pending primary" onclick={() => store.showPending()}>
    <Icon name="chevron" size={13} />
    {store.pendingNew ? (store.pendingNew === 1 ? "1 new meme" : `${store.pendingNew} new memes`) : "Show the latest"}
  </button>
{/if}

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
    background: var(--bg-1);
    cursor: pointer;
    outline: 1px solid transparent;
    outline-offset: 2px;
    transition: outline-color 0.12s var(--ease), opacity 0.12s;
  }
  .tile:hover {
    outline-color: var(--line-strong);
  }
  .tile.focused:not(.selected) {
    outline: 1px dashed var(--text-3);
  }
  .tile.selected {
    outline: 2px solid var(--accent);
  }
  .tile.dragging {
    opacity: 0.35;
  }
  .tile img,
  .tile video {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
    transition: transform 0.3s var(--ease), filter 0.2s var(--ease), opacity 0.15s;
  }
  .rows .tile img,
  .rows .tile video {
    object-fit: cover;
  }
  .pending {
    position: absolute;
    top: 12px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 20;
    border-radius: 999px;
    padding: 6px 14px;
    box-shadow: 0 8px 24px var(--shadow);
  }
  .pending :global(svg) {
    transform: rotate(-90deg);
  }
  .tile:hover img {
    transform: scale(1.025);
    filter: brightness(1.06);
  }
  .placeholder {
    width: 100%;
    height: 100%;
    display: grid;
    place-items: center;
    color: var(--text-3);
  }
  /* A sound's play button, in the middle of its waveform. */
  .play {
    position: absolute;
    left: 50%;
    top: 50%;
    width: 38px;
    height: 38px;
    margin: -19px 0 0 -19px;
    padding: 0 0 0 2px;
    border: none;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--bg) 78%, transparent);
    color: var(--text);
    cursor: pointer;
    transition: background 0.12s var(--ease), transform 0.12s var(--ease);
  }
  .play:hover {
    background: var(--accent);
    color: var(--accent-fg);
    transform: scale(1.06);
  }
  .play.on {
    padding-left: 0;
    background: var(--accent);
    color: var(--accent-fg);
  }
  /* The waveform fills the tile, whatever its shape. */
  .tile img.wave,
  .rows .tile img.wave {
    object-fit: fill;
  }
  .sname {
    position: absolute;
    left: 8px;
    right: 8px;
    top: calc(50% + 26px);
    display: flex;
    justify-content: center;
    pointer-events: none;
  }
  .sname span {
    max-width: 100%;
    padding: 2px 7px;
    border-radius: 3px;
    background: color-mix(in srgb, var(--bg) 82%, transparent);
    color: var(--text);
    font-size: 11.5px;
    line-height: 1.3;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .played {
    position: absolute;
    left: 0;
    bottom: 0;
    height: 3px;
    background: var(--accent);
    pointer-events: none;
  }
  .textcard {
    height: 100%;
    padding: 12px 12px 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    overflow: hidden;
    transition: padding 0.12s var(--ease);
  }
  .tt {
    font-weight: 650;
    font-size: 13px;
  }
  .tb {
    color: var(--text-2);
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow: hidden;
    -webkit-mask-image: linear-gradient(to bottom, black 70%, transparent);
    mask-image: linear-gradient(to bottom, black 70%, transparent);
  }
  /* Media type: small, quiet, bottom-left. */
  .badges {
    position: absolute;
    left: 6px;
    bottom: 6px;
    display: flex;
    gap: 3px;
    transition: opacity 0.12s;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    height: 17px;
    font: 600 10px/1 var(--mono);
    letter-spacing: 0.03em;
    padding: 0 5px;
    border-radius: 3px;
    background: color-mix(in srgb, var(--bg) 82%, transparent);
    color: var(--text);
  }
  .badge.discord {
    color: var(--text-2);
    padding: 0 4px;
  }
  .marks {
    position: absolute;
    top: 7px;
    right: 7px;
    display: flex;
    gap: 3px;
  }
  .fav {
    width: 20px;
    height: 20px;
    display: grid;
    place-items: center;
    border-radius: 3px;
    background: color-mix(in srgb, var(--bg) 82%, transparent);
    color: var(--accent);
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
    border: 1.5px solid color-mix(in srgb, var(--text) 85%, transparent);
    background: color-mix(in srgb, var(--bg) 60%, transparent);
    color: transparent;
    display: grid;
    place-items: center;
    opacity: 0;
    transition: opacity 0.12s var(--ease), background 0.12s;
  }
  .tile:hover .tick,
  .picking .tick,
  .tick:focus-visible {
    opacity: 1;
  }
  .tick:hover:not(:disabled) {
    background: color-mix(in srgb, var(--bg) 85%, transparent);
    border-color: var(--text);
    color: var(--text-2);
  }
  .tick.on,
  .tick.on:hover:not(:disabled) {
    opacity: 1;
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
  }
  .picking .tile:not(.selected) img,
  .picking .tile:not(.selected) video {
    opacity: 0.8;
  }
  /* Hover copy buttons, bottom-right (the badges are bottom-left). */
  .quick {
    position: absolute;
    right: 6px;
    bottom: 6px;
    display: flex;
    gap: 3px;
    opacity: 0;
    transform: translateY(2px);
    transition: opacity 0.12s var(--ease), transform 0.12s var(--ease);
    pointer-events: none;
  }
  .tile:hover .quick,
  .quick:focus-within {
    opacity: 1;
    transform: none;
    pointer-events: auto;
  }
  .quick button {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 24px;
    padding: 0 8px;
    font-size: 11.5px;
    font-weight: 600;
    border-radius: var(--radius-sm);
    border: 1px solid var(--line);
    background: var(--bg-1);
    color: var(--text);
  }
  .quick button.icon {
    width: 24px;
    padding: 0;
    justify-content: center;
  }
  .quick button:hover:not(:disabled) {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
  }
  .picking .textcard,
  .tile.selected .textcard {
    padding-top: 34px;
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
    font-size: 18px;
    font-weight: 650;
  }
  .empty .row {
    display: flex;
    gap: 8px;
    margin-top: 10px;
  }
  .drag-ghost {
    position: fixed;
    z-index: 90;
    pointer-events: none;
    background: var(--accent);
    color: var(--accent-fg);
    padding: 5px 10px;
    border-radius: var(--radius);
    font-size: 12px;
    font-weight: 600;
  }
  .drag-ghost.idle {
    background: var(--bg-2);
    color: var(--text-2);
    border: 1px solid var(--line);
  }
</style>
