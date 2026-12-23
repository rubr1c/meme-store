<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store, actions } from "./store.svelte";
  import { sound } from "./sound.svelte";
  import { api, fileSrc, displayName, formatBytes, type ItemDetail } from "./api";

  let item = $derived(store.items[store.indexOf(store.viewerId ?? -1)]);

  // ------------------------------------------------------------ next / previous
  let stepping = false;
  async function step(d: number) {
    if (stepping) return;
    const i = store.indexOf(store.viewerId ?? -1);
    let next = store.items[i + d];
    // At the end of what's loaded: load the next page instead of stopping.
    if (!next && d > 0 && store.items.length < store.total) {
      stepping = true;
      try {
        await store.loadMore();
      } finally {
        stepping = false;
      }
      next = store.items[i + d];
    }
    if (next) {
      store.viewerId = next.id;
      store.select(next.id);
    }
  }

  // ------------------------------------------------------------ zoom & pan
  let scale = $state(1);
  let tx = $state(0);
  let ty = $state(0);
  let stage: HTMLDivElement | undefined = $state();
  let media: HTMLElement | undefined = $state();
  let panning: { x: number; y: number; tx: number; ty: number } | null = null;

  $effect(() => {
    void store.viewerId;
    scale = 1;
    tx = 0;
    ty = 0;
    rate = 1;
  });

  /** Zoom to `next`, keeping the point under (mx, my) where it is. */
  function zoomTo(next: number, mx?: number, my?: number) {
    next = Math.min(10, Math.max(1, next));
    if (next === 1) {
      scale = 1;
      tx = 0;
      ty = 0;
      return;
    }
    const r = stage?.getBoundingClientRect();
    if (r && mx != null && my != null) {
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      tx = mx - cx - ((mx - cx - tx) * next) / scale;
      ty = my - cy - ((my - cy - ty) * next) / scale;
    } else {
      tx = (tx * next) / scale;
      ty = (ty * next) / scale;
    }
    scale = next;
  }

  $effect(() => {
    const el = stage;
    if (!el) return;
    // Not passive: the wheel zooms the picture instead of scrolling the page.
    const onWheel = (e: WheelEvent) => {
      if (item?.kind === "text" || item?.kind === "audio") return;
      e.preventDefault();
      zoomTo(scale * (e.deltaY < 0 ? 1.2 : 1 / 1.2), e.clientX, e.clientY);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });

  function onDouble(e: MouseEvent) {
    if (scale > 1) return zoomTo(1);
    // Actual size (one picture pixel per screen pixel), or 2x for small pictures.
    const img = media as HTMLImageElement | undefined;
    const natural = img && "naturalWidth" in img ? img.naturalWidth : 0;
    const shown = media?.getBoundingClientRect().width ?? 0;
    const actual = natural && shown ? natural / shown / devicePixelRatio : 0;
    zoomTo(actual > 1.1 ? actual : 2, e.clientX, e.clientY);
  }

  function onDown(e: PointerEvent) {
    if (scale <= 1 || e.button !== 0) return;
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    panning = { x: e.clientX, y: e.clientY, tx, ty };
  }
  function onMove(e: PointerEvent) {
    if (!panning) return;
    tx = panning.tx + e.clientX - panning.x;
    ty = panning.ty + e.clientY - panning.y;
  }
  function onUp() {
    panning = null;
  }

  // ------------------------------------------------------------ video
  /** The video being shown, or the sound being played (same keys: Space, [ and ]). */
  let video: HTMLVideoElement | HTMLAudioElement | undefined = $state();
  const RATES = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2];
  let rate = $state(1);
  $effect(() => {
    if (video) video.playbackRate = rate;
  });
  function frame(d: number) {
    if (!video) return;
    video.pause();
    video.currentTime = Math.max(0, Math.min(video.duration || 0, video.currentTime + d / 30));
  }
  function speed(d: number) {
    const i = RATES.indexOf(rate);
    rate = RATES[Math.max(0, Math.min(RATES.length - 1, (i < 0 ? 3 : i) + d))];
  }

  // A sound started from a tile stops when the viewer opens (it has its own player).
  $effect(() => {
    if (store.viewerId != null) sound.stop();
  });

  // ------------------------------------------------------------ info panel
  let showInfo = $state(localStorage.getItem("viewerInfo") === "1");
  let detail = $state<ItemDetail | null>(null);
  $effect(() => {
    const id = store.viewerId;
    if (!showInfo || id == null) return;
    let live = true;
    api.getItem(id).then((d) => live && (detail = d), () => live && (detail = null));
    return () => {
      live = false;
    };
  });
  function toggleInfo() {
    showInfo = !showInfo;
    localStorage.setItem("viewerInfo", showInfo ? "1" : "0");
  }

  function onKey(e: KeyboardEvent) {
    const ctrl = e.ctrlKey || e.metaKey;
    const k = e.key.toLowerCase();
    if (e.key === "Escape") store.viewerId = null;
    else if (e.key === "ArrowRight") step(1);
    else if (e.key === "ArrowLeft") step(-1);
    else if (ctrl && e.shiftKey && k === "c" && item && item.kind !== "audio") copyPicture();
    else if (ctrl && k === "c" && item) actions.copyFiles([item.id]);
    else if (k === "f" && !ctrl && item) actions.toggleFavorite([item.id]);
    else if (k === "l" && !ctrl && item) actions.copyDiscordLinks([item.id]);
    else if (k === "i" && !ctrl) toggleInfo();
    else if (k === "t" && !ctrl && item) actions.addTags([item.id]);
    else if (k === "e" && !ctrl && (item?.kind === "video" || item?.kind === "gif" || item?.kind === "image") && store.view !== "trash") openEditor();
    else if (k === "p" && !ctrl && !e.shiftKey && item && store.view !== "trash") actions.togglePin([item.id]);
    else if (k === "c" && !ctrl && !e.shiftKey && item && item.kind !== "text" && item.kind !== "audio" && store.view !== "trash") openMaker();
    else if ((e.key === "+" || e.key === "=") && !ctrl) zoomTo(scale * 1.25);
    else if (e.key === "-" && !ctrl) zoomTo(scale / 1.25);
    else if (e.key === "0" && !ctrl) zoomTo(1);
    else if (e.key === " " && video) video.paused ? video.play() : video.pause();
    else if (e.key === "," && video) frame(-1);
    else if (e.key === "." && video) frame(1);
    else if (e.key === "[" && video) speed(-1);
    else if (e.key === "]" && video) speed(1);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  function openEditor() {
    if (!item) return;
    video?.pause();
    if (item.kind === "image") store.pictureIds = [item.id];
    else store.editId = item.id;
  }

  function openMaker() {
    if (!item) return;
    video?.pause();
    actions.addWords(item);
  }

  function copyPicture() {
    if (!item) return;
    if (item.kind === "video" && video) actions.copyFrame(item.id, video.currentTime * 1000);
    else actions.copyImage(item.id);
  }
</script>

<svelte:window onkeydowncapture={(e) => !store.tagIds && store.editId == null && store.textId == null && store.pictureIds == null && onKey(e)} />

{#if item}
  <div class="viewer" class:info={showInfo} role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.viewerId = null)}>
    <div class="bar">
      <span class="name">{displayName(item)}</span>
      {#if scale > 1}<button class="ghost zoom" onclick={() => zoomTo(1)} title="Fit (0)">{Math.round(scale * 100)}%</button>{/if}
      {#if rate !== 1}<span class="badge mono" title="Speed ([ and ])">{rate}×</span>{/if}
      <div class="spacer"></div>
      {#if item.kind === "text"}
        <button onclick={() => actions.copyText(item.id)}><Icon name="copy" />Copy text</button>
      {:else}
        <button class="primary" onclick={() => actions.copyFiles([item.id])} title="Copy (Ctrl+C)"><Icon name="copy" />Copy</button>
        <button onclick={() => actions.copyDiscordLinks([item.id])} title="Copy Discord link (L)"><Icon name="link" />Discord link</button>
        {#if store.tooBigForDiscord(item)}
          <button onclick={() => actions.copyForDiscord(item.id)} title="Copy a smaller copy that fits Discord's {store.discordMb} MB limit"><Icon name="discord" />Fit for Discord</button>
        {/if}
        {#if item.kind !== "audio"}
          <button onclick={copyPicture} title={item.kind === "video" ? "Copy this frame as a picture (Ctrl+Shift+C)" : "Copy as a picture, for apps that don't take files (Ctrl+Shift+C)"}>
            <Icon name="image" />{item.kind === "video" ? "Copy frame" : "Copy picture"}
          </button>
        {/if}
        {#if (item.kind === "video" || item.kind === "gif") && store.view !== "trash"}
          <button onclick={openEditor} title="Trim, cut out parts or remove the sound (E)"><Icon name="scissors" />Edit</button>
        {:else if item.kind === "image" && store.view !== "trash"}
          <button onclick={openEditor} title="Crop, turn, blur or stitch pictures together (E)"><Icon name="crop" />Edit</button>
        {/if}
        {#if item.kind !== "audio" && store.view !== "trash"}
          <button onclick={openMaker} title="Put text on it, as a new meme (C)"><Icon name="type" />Add text</button>
        {/if}
        {#if item.kind === "video" && store.view !== "trash"}
          <button onclick={() => actions.saveSound(item.id)} title="Save this video's sound as a meme of its own (the video stays)"><Icon name="volume" />Save sound</button>
        {/if}
      {/if}
      <button class="icon" class:fav={item.favorite} onclick={() => actions.toggleFavorite([item.id])} title="Favorite (F)"><Icon name="star" fill={item.favorite} /></button>
      {#if store.view !== "trash"}
        <button class="icon" class:fav={item.pinned} onclick={() => actions.togglePin([item.id])} title={item.pinned ? "Unpin from the quick picker (P)" : "Pin to the top of the quick picker (P)"}><Icon name="pin" fill={item.pinned} /></button>
      {/if}
      <button class="icon" class:on={showInfo} onclick={toggleInfo} title="Text, tags and folders (I)"><Icon name="text" /></button>
      <button class="icon" title="Close (Esc)" onclick={() => (store.viewerId = null)}><Icon name="x" /></button>
    </div>
    <button class="nav left" onclick={() => step(-1)} title="Previous (←)"><Icon name="chevron" size={22} /></button>
    <div class="stage" bind:this={stage} role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.viewerId = null)}>
      {#if item.kind === "text"}
        <div class="text selectable">{item.text_preview}</div>
      {:else if item.kind === "audio"}
        <div class="sound">
          {#if item.thumb_path}<img src={fileSrc(item.thumb_path)} alt="" draggable="false" />{:else}<div class="nowave"><Icon name="volume" size={56} /></div>{/if}
          {#key item.id}
            <audio bind:this={video} src={fileSrc(item.media_path)} controls autoplay></audio>
          {/key}
        </div>
      {:else if item.kind === "video"}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video
          bind:this={video}
          src={fileSrc(item.media_path)}
          controls={scale === 1}
          autoplay
          loop
          style:transform="translate({tx}px, {ty}px) scale({scale})"
          ondblclick={onDouble}
          onpointerdown={onDown}
          onpointermove={onMove}
          onpointerup={onUp}
          class:grab={scale > 1}
        ></video>
      {:else}
        <img
          bind:this={media}
          src={fileSrc(item.media_path)}
          alt=""
          draggable="false"
          style:transform="translate({tx}px, {ty}px) scale({scale})"
          ondblclick={onDouble}
          onpointerdown={onDown}
          onpointermove={onMove}
          onpointerup={onUp}
          class:grab={scale > 1}
        />
      {/if}
    </div>
    <button class="nav right" onclick={() => step(1)} title="Next (→)"><Icon name="chevron" size={22} /></button>
    {#if showInfo}
      <aside class="panel selectable">
        {#if detail && detail.id === item.id}
          {#if item.kind !== "audio"}
            <div class="eyebrow">Text in it</div>
            {#if detail.ocr_text?.trim()}
              <p class="ocr">{detail.ocr_text}</p>
            {:else}
              <p class="faint">{item.kind === "text" ? "Text meme" : "No text found"}</p>
            {/if}
          {/if}
          <div class="eyebrow">Tags</div>
          <div class="chips">
            {#each detail.tags as t (t.name)}<span class="chip">{t.name}</span>{:else}<span class="faint">None</span>{/each}
            <button class="ghost add" onclick={() => actions.addTags([item.id])} title="Edit tags (T)"><Icon name="tag" size={12} />Edit</button>
          </div>
          <div class="eyebrow">Folders</div>
          {#each detail.folders as f (f.id)}<div class="folder"><Icon name="folder" size={12} />{f.path}</div>{:else}<div class="faint">None</div>{/each}
          {#if detail.note}
            <div class="eyebrow">Note</div>
            <p class="note">{detail.note}</p>
          {/if}
          <div class="eyebrow">File</div>
          <div class="faint small">
            {#if item.width}{item.width} × {item.height} · {/if}{formatBytes(detail.size)}{#if detail.discord.length} · on Discord{/if}
          </div>
        {/if}
      </aside>
    {/if}
  </div>
{/if}

<style>
  .viewer {
    position: fixed;
    inset: 0;
    z-index: 80;
    background: color-mix(in srgb, var(--bg) 96%, transparent);
    display: grid;
    grid-template-rows: auto 1fr;
    grid-template-columns: 1fr;
  }
  .viewer.info {
    grid-template-columns: 1fr 300px;
  }
  .bar {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
  }
  .name {
    font-weight: 600;
  }
  .zoom {
    font: 12px var(--mono);
    color: var(--text-2);
    padding: 3px 8px;
  }
  .badge {
    font-size: 12px;
    color: var(--accent-text);
    background: var(--accent-soft);
    padding: 2px 7px;
    border-radius: var(--radius-sm);
  }
  .spacer {
    flex: 1;
  }
  .stage {
    display: grid;
    place-items: center;
    min-height: 0;
    min-width: 0;
    padding: 0 70px 30px;
    overflow: hidden;
  }
  .stage img,
  .stage video {
    max-width: 100%;
    max-height: calc(100vh - 100px);
    object-fit: contain;
    transform-origin: center center;
    will-change: transform;
  }
  .sound {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 18px;
    width: min(720px, 100%);
  }
  .sound img,
  .nowave {
    width: 100%;
    aspect-ratio: 16 / 9;
    border-radius: 10px;
    background: #000;
  }
  .nowave {
    display: grid;
    place-items: center;
    color: var(--text-3);
  }
  .sound audio {
    width: 100%;
  }
  .grab {
    cursor: grab;
  }
  .grab:active {
    cursor: grabbing;
  }
  .text {
    max-width: 760px;
    white-space: pre-wrap;
    font-size: 16px;
    line-height: 1.6;
    background: var(--bg-1);
    padding: 24px;
    border-radius: 10px;
    max-height: calc(100vh - 120px);
    overflow: auto;
  }
  .nav {
    position: fixed;
    top: 50%;
    transform: translateY(-50%);
    background: color-mix(in srgb, var(--text) 6%, transparent);
    border: none;
    border-radius: 50%;
    width: 44px;
    height: 44px;
    justify-content: center;
    z-index: 2;
  }
  .nav.left {
    left: 14px;
  }
  .nav.left :global(svg) {
    transform: rotate(180deg);
  }
  .nav.right {
    right: 14px;
  }
  .info .nav.right {
    right: 314px;
  }
  .fav {
    color: var(--accent);
  }
  button.on {
    color: var(--accent-text);
    border-color: var(--accent-line);
  }
  .panel {
    background: var(--bg-1);
    border-left: 1px solid var(--line);
    padding: 6px 16px 16px;
    overflow-y: auto;
    min-height: 0;
  }
  .panel .eyebrow {
    margin: 16px 0 8px;
  }
  .ocr,
  .note {
    margin: 0;
    white-space: pre-wrap;
    line-height: 1.5;
    color: var(--text);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    align-items: center;
  }
  .chips .chip {
    padding: 0 8px;
  }
  .add {
    padding: 2px 6px;
    font-size: 12px;
    color: var(--text-2);
  }
  .folder {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
    padding: 2px 0;
  }
  .small {
    font-size: 12px;
  }
</style>
