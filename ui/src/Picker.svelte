<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./lib/Icon.svelte";
  import { api, fileSrc, displayName, formatDuration, type Gif, type ItemSummary, type PickerTarget } from "./lib/api";

  const COLS = 5;
  const LIMIT = 60;
  /** The tab that looks for GIFs online instead of in the library. */
  const FIND = "find:gifs";
  const FILTERS = [
    { q: "", label: "All" },
    { q: "is:fav", label: "Favorites" },
    { q: "type:gif", label: "GIFs" },
    { q: "type:video", label: "Videos" },
    { q: "type:image", label: "Pictures" },
    { q: "type:text", label: "Text" },
    { q: "type:audio", label: "Sounds" },
    { q: FIND, label: "Find GIFs" },
  ];
  /** Tab / Shift+Tab switches; the choice is kept for next time. */
  let filter = $state(Math.max(0, FILTERS.findIndex((f) => f.q === localStorage.getItem("pickerFilter"))));

  let query = $state("");
  let items = $state<ItemSummary[]>([]);
  let recentCount = $state(0);
  /** How many at the start of the list are pins (as the list was loaded). */
  let pinnedCount = $state(0);
  /** The sound being played, if any (Ctrl+Space, or the preview's player). */
  let player: HTMLAudioElement | undefined = $state();
  let sel = $state(0);
  let busy = $state(false);
  let makingGif = $state(false);
  let error = $state("");
  let hotkey = $state("");
  let autopaste = $state(true);
  let recording = $state(false);
  let input: HTMLInputElement | undefined = $state();
  let grid: HTMLDivElement | undefined = $state();
  let seq = 0;
  let finding = $derived(FILTERS[filter].q === FIND);
  let current = $derived(finding ? undefined : items[sel]);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let target = $state<PickerTarget>("unknown");

  // ------------------------------------------------------------ find GIFs
  type Section = { label: string; gifs: Gif[] };
  /** What is listed. Starring doesn't reorder it, so tiles never move under the pointer. */
  let sections = $state.raw<Section[]>([]);
  let gifs = $derived(sections.flatMap((s) => s.gifs));
  let currentGif = $derived(finding ? gifs[sel] : undefined);
  let stars = $state.raw<Set<string>>(new Set());
  let favorites: Gif[] = [];
  let searching = $state(false);
  let gifError = $state("");

  /** Your own GIFs show at once; the ones from the web are added when they arrive. */
  async function loadGifs(wait = 0) {
    const my = ++seq;
    clearTimeout(timer);
    const q = query.trim();
    gifError = "";
    searching = true;
    sel = 0;
    let mine: Section[];
    if (q) {
      const words = q.toLowerCase().split(/\s+/);
      const matching = favorites.filter((g) => words.every((w) => `${g.title} ${g.id}`.toLowerCase().includes(w)));
      mine = [{ label: "Favorites", gifs: matching }];
    } else {
      try {
        const home = await api.gifHome();
        if (my !== seq) return;
        favorites = home.favorites;
        stars = new Set(favorites.map((g) => g.id));
        mine = [{ label: "Used lately", gifs: home.recent }, { label: "Favorites", gifs: favorites }];
      } catch (e) {
        if (my === seq) (gifError = String(e)), (searching = false);
        return;
      }
    }
    const show = (web: Gif[]) => {
      const have = new Set(mine.flatMap((s) => s.gifs.map((g) => g.id)));
      sections = [...mine, { label: q ? "From the web" : "Trending", gifs: web.filter((g) => !have.has(g.id)) }].filter((s) => s.gifs.length);
    };
    show([]);
    if (wait) await new Promise((r) => (timer = setTimeout(r, wait)));
    if (my !== seq) return;
    try {
      const web = q ? await api.gifSearch(q) : await api.gifTrending();
      if (my === seq) show(web);
    } catch (e) {
      if (my === seq) gifError = String(e);
    } finally {
      if (my === seq) searching = false;
    }
  }

  async function star(g: Gif | undefined) {
    if (!g) return;
    const on = !stars.has(g.id);
    const set = (v: boolean) => {
      const next = new Set(stars);
      if (v) next.add(g.id);
      else next.delete(g.id);
      stars = next;
      favorites = [...(v ? [g] : []), ...favorites.filter((f) => f.id !== g.id)];
    };
    set(on);
    try {
      await api.gifFavorite(g.id, on);
      error = "";
    } catch (e) {
      set(!on);
      error = String(e);
    }
    input?.focus();
  }

  /** Pin the meme to the top of the picker, or unpin it. The list shown doesn't reorder: the
   *  meme is at the top (or gone from there) the next time the picker opens. */
  async function pin(it: ItemSummary | undefined) {
    if (!it) return;
    const on = !it.pinned;
    const set = (v: boolean) => (items = items.map((x) => (x.id === it.id ? { ...x, pinned: v } : x)));
    set(on);
    try {
      await api.setPinned([it.id], on);
      error = "";
    } catch (e) {
      set(!on);
      error = String(e);
    }
    input?.focus();
  }

  /** Play the selected sound, or stop it. */
  function playSound() {
    if (!player) return;
    if (player.paused) {
      player.currentTime = 0;
      player.play().catch(() => {});
    } else player.pause();
  }

  /** Nothing keeps playing (or stays in memory) while the picker is closed. */
  function closed() {
    player?.pause();
    if (!finding) return;
    seq++;
    clearTimeout(timer);
    sections = [];
  }

  /** The tile straight above or below (the sections' last rows are not full). */
  function moveRow(down: boolean) {
    const tiles = [...(grid?.querySelectorAll<HTMLElement>(".tile") ?? [])];
    const from = tiles[sel];
    if (!from) return;
    const beyond = tiles.filter((t) => (down ? t.offsetTop > from.offsetTop : t.offsetTop < from.offsetTop));
    if (!beyond.length) return;
    const row = (down ? Math.min : Math.max)(...beyond.map((t) => t.offsetTop));
    const gap = (t: HTMLElement) => Math.abs(t.offsetLeft - from.offsetLeft);
    const to = beyond.filter((t) => t.offsetTop === row).reduce((a, b) => (gap(b) < gap(a) ? b : a));
    move(tiles.indexOf(to) - sel);
  }

  /** What Enter pastes for a GIF. */
  const GIF_AS: Record<PickerTarget, string> = { chat: "GIF (as MP4)", discord: "link", other: "GIF", unknown: "link" };
  let enterHint = $derived(finding || current?.kind === "gif" ? GIF_AS[target] : current?.kind === "audio" ? "sound file" : current?.kind === "text" ? "text" : "link");

  // ------------------------------------------------------------ memes
  async function load() {
    if (finding) return loadGifs();
    const my = ++seq;
    const q = query.trim();
    const f = FILTERS[filter].q;
    try {
      if (!q) {
        // Nothing typed: your pins, then the memes you use often and lately, then the newest.
        const [pins, used, newest] = await Promise.all([
          api.search({ query: `is:pinned ${f}`, folder_id: null, sort: "auto", offset: 0, limit: LIMIT }).then((r) => r.items),
          api.search({ query: `is:recent ${f}`, folder_id: null, sort: "frecent", offset: 0, limit: 40 }).then((r) => r.items),
          api.search({ query: f, folder_id: null, sort: "newest", offset: 0, limit: LIMIT }),
        ]);
        if (my !== seq) return;
        const seen = new Set(pins.map((i) => i.id));
        const recent = used.filter((i) => !seen.has(i.id));
        for (const i of recent) seen.add(i.id);
        // Pins are never cut off; the rest fills up to the usual length.
        items = [...pins, ...[...recent, ...newest.items.filter((i) => !seen.has(i.id))].slice(0, Math.max(COLS * 2, LIMIT - pins.length))];
        pinnedCount = pins.length;
        recentCount = recent.length;
      } else {
        const r = await api.search({ query: `${q} ${f}`, folder_id: null, sort: "auto", offset: 0, limit: LIMIT, fill: true });
        if (my !== seq) return;
        items = r.items;
        pinnedCount = recentCount = 0;
      }
      sel = 0;
      error = "";
    } catch (e) {
      if (my === seq) error = String(e);
    }
  }

  function onInput() {
    if (finding) return void loadGifs(query.trim() ? 300 : 0);
    clearTimeout(timer);
    timer = setTimeout(load, 90);
  }

  async function open() {
    query = "";
    error = "";
    recording = false;
    busy = false;
    try {
      const s = await api.pickerSettings();
      hotkey = s.hotkey;
      autopaste = s.autopaste;
      target = await api.pickerTarget();
    } catch {}
    await load();
    await tick();
    input?.focus();
    grid?.scrollTo({ top: 0 });
  }

  function setFilter(i: number) {
    filter = (i + FILTERS.length) % FILTERS.length;
    localStorage.setItem("pickerFilter", FILTERS[filter].q);
    error = "";
    sel = 0;
    load();
    input?.focus();
  }

  type Mode = "link" | "file" | "picture" | "gif";
  /** What a click or Enter means with these keys held. */
  const modeOf = (e: { altKey: boolean; shiftKey: boolean; ctrlKey: boolean }): Mode => (e.altKey ? "picture" : e.shiftKey ? "file" : e.ctrlKey ? "gif" : "link");

  async function pick(i: number, mode: Mode) {
    const it = finding ? gifs[i] : items[i];
    if (!it || busy) return;
    busy = true;
    makingGif = mode === "gif" && "kind" in it && it.kind === "video";
    sel = i;
    try {
      error = "";
      if (typeof it.id === "string") await api.gifPick(it.id, mode === "gif" ? "link" : mode);
      else await api.pickerPick(it.id, mode);
    } catch (e) {
      error = String(e);
    } finally {
      busy = makingGif = false;
    }
  }

  function move(d: number) {
    const n = finding ? gifs.length : items.length;
    if (!n) return;
    sel = Math.max(0, Math.min(n - 1, sel + d));
    tick().then(() => grid?.querySelector(".sel")?.scrollIntoView({ block: "nearest" }));
  }

  function onKey(e: KeyboardEvent) {
    if (recording) return recordKey(e);
    if (e.key === "Escape") {
      e.preventDefault();
      if (query) {
        query = "";
        load();
      } else api.pickerHide();
    } else if (e.key === "Tab") {
      e.preventDefault();
      setFilter(filter + (e.shiftKey ? -1 : 1));
    } else if (e.key === "Enter") {
      e.preventDefault();
      pick(sel, modeOf(e));
    } else if (finding && e.ctrlKey && e.key.toLowerCase() === "f") {
      e.preventDefault();
      star(currentGif);
    } else if (!finding && e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "p") {
      e.preventDefault();
      pin(current);
    } else if (!finding && e.ctrlKey && !e.shiftKey && e.code === "Space" && current?.kind === "audio") {
      e.preventDefault();
      playSound();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      // By where the tiles are: sections (pins, recent) end in rows that are not full.
      e.preventDefault();
      moveRow(e.key === "ArrowDown");
    } else if (e.key === "ArrowRight" && (input?.selectionStart ?? 0) >= query.length) {
      e.preventDefault();
      move(1);
    } else if (e.key === "ArrowLeft" && (input?.selectionStart ?? 0) === 0) {
      e.preventDefault();
      move(-1);
    } else if (e.key === "PageDown") {
      e.preventDefault();
      move(COLS * 3);
    } else if (e.key === "PageUp") {
      e.preventDefault();
      move(-COLS * 3);
    }
  }

  // ------------------------------------------------------------ hotkey
  const shown = (h: string) => h.replace(/Super/g, "Win").replace(/\+/g, " + ");

  function keyName(code: string): string | null {
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit\d$/.test(code)) return code.slice(5);
    if (/^F\d{1,2}$/.test(code)) return code;
    if (/^(Shift|Control|Alt|Meta|OS)(Left|Right)?$/.test(code)) return null;
    return code;
  }

  async function recordKey(e: KeyboardEvent) {
    e.preventDefault();
    if (e.key === "Escape") return void (recording = false);
    const key = keyName(e.code);
    if (!key) return;
    const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
    if (!mods.length && !/^F\d/.test(key)) {
      error = "Use at least one of Ctrl, Alt, Shift or Win with the key";
      return;
    }
    recording = false;
    try {
      hotkey = await api.pickerSetHotkey([...mods, key].join("+"));
      error = "";
    } catch (err) {
      error = String(err);
    }
    input?.focus();
  }

  async function toggleAutopaste() {
    autopaste = !autopaste;
    await api.pickerSetAutopaste(autopaste);
    input?.focus();
  }

  onMount(() => {
    // A window made on the shortcut is shown once its memes are there.
    open().finally(() => api.pickerReady().catch(() => {}));
    const un = listen("picker-open", () => open());
    const un2 = listen("picker-closed", () => closed());
    return () => {
      un.then((f) => f());
      un2.then((f) => f());
    };
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="picker">
  <div class="search">
    <Icon name="search" size={17} />
    <input
      bind:this={input}
      bind:value={query}
      oninput={onInput}
      placeholder={finding ? "Search GIFs on the web…" : "Search your memes…"}
      spellcheck="false"
      autocomplete="off"
    />
    {#if busy || (finding && searching)}<span class="spin"></span>{/if}
  </div>

  <div class="filters">
    {#each FILTERS as f, i (f.label)}
      <button class:on={i === filter} onclick={() => setFilter(i)}>{f.label}</button>
    {/each}
    <span class="tabhint"><kbd>Tab</kbd> switches</span>
  </div>

  <div class="body">
  <div class="grid" bind:this={grid}>
   {#if finding}
    {#each sections as s, n (s.label)}
      {@const start = sections.slice(0, n).reduce((sum, x) => sum + x.gifs.length, 0)}
      <div class="label">{s.label}</div>
      {#each s.gifs as g, k (g.id)}
        {@const i = start + k}
        <div class="tile" class:sel={i === sel} role="presentation" onpointermove={() => (sel = i)}>
          <button class="hit" onclick={(e) => pick(i, modeOf(e))} title={g.title} aria-label={g.title || "GIF"}>
            {#if g.webp_path || g.webp}
              <img src={g.webp_path ? fileSrc(g.webp_path) : g.webp} alt="" loading="lazy" draggable="false" />
            {:else}
              <!-- svelte-ignore a11y_media_has_caption -->
              <video src={g.mp4_path ? fileSrc(g.mp4_path) : g.mp4} autoplay muted loop playsinline></video>
            {/if}
          </button>
          <button class="star" class:on={stars.has(g.id)} onclick={() => star(g)} title={stars.has(g.id) ? "Remove from favorites (Ctrl+F)" : "Add to favorites (Ctrl+F)"} aria-label="Favorite" aria-pressed={stars.has(g.id)}>
            <Icon name="star" size={14} fill={stars.has(g.id)} />
          </button>
        </div>
      {/each}
    {/each}
    {#if gifError}
      <p class="empty short">{gifError} <button class="link" onclick={() => loadGifs()}>Try again</button></p>
    {:else if !searching && query.trim() && !sections.some((s) => s.label !== "Favorites")}
      <p class="empty short">No {sections.length ? "other " : ""}GIFs found</p>
    {/if}
   {:else}
    {#each items as it, i (it.id)}
      {#if pinnedCount}
        {#if i === 0}<div class="label">Pinned</div>{/if}
        {#if i === pinnedCount}<div class="label">{recentCount ? "Recent first" : "Newest"}</div>{/if}
      {:else if i === 0 && recentCount}
        <div class="label">Recent first</div>
      {/if}
      <div class="tile" class:sel={i === sel} role="presentation" onpointermove={() => (sel = i)}>
        <button class="hit" onclick={(e) => pick(i, modeOf(e))} title={displayName(it)} aria-label={displayName(it)}>
          {#if it.kind === "text"}
            <span class="text">{it.text_preview || it.title}</span>
          {:else if it.kind === "audio" && !it.thumb_path}
            <span class="nowave"><Icon name="volume" size={26} /></span>
          {:else}
            <img src={fileSrc(it.thumb_path ?? it.media_path)} alt="" loading="lazy" draggable="false" />
          {/if}
          {#if it.kind === "audio"}<span class="sname">{displayName(it)}</span>{/if}
          {#if it.kind === "video"}<span class="badge"><Icon name="video" size={11} />{formatDuration(it.duration_ms)}</span>{/if}
          {#if it.kind === "audio"}<span class="badge"><Icon name="volume" size={11} />{formatDuration(it.duration_ms)}</span>{/if}
          {#if it.kind === "gif"}<span class="badge">GIF</span>{/if}
          {#if it.on_discord && it.kind !== "audio"}<span class="dc" title="On Discord: Enter copies the link"><Icon name="link" size={11} /></span>{/if}
        </button>
        <button class="star" class:on={it.pinned} onclick={() => pin(it)} title={it.pinned ? "Unpin (Ctrl+P)" : "Pin to the top (Ctrl+P)"} aria-label="Pin" aria-pressed={it.pinned}>
          <Icon name="pin" size={13} fill={it.pinned} />
        </button>
      </div>
    {:else}
      <p class="empty">{query.trim() || filter ? "No memes match" : "No memes yet"}</p>
    {/each}
   {/if}
  </div>

  <aside class="preview">
    {#if currentGif}
      <div class="stage">
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={currentGif.mp4_path ? fileSrc(currentGif.mp4_path) : currentGif.mp4} autoplay muted loop playsinline></video>
      </div>
      <div class="pname" title={currentGif.title}>{currentGif.title}</div>
      <div class="pmeta">
        {#if currentGif.width}{currentGif.width}×{currentGif.height}{/if}
        {#if stars.has(currentGif.id)} · favorite{/if}
      </div>
    {:else if current}
      <div class="stage">
        {#if current.kind === "text"}
          <p class="ptext">{current.text_preview || current.title}</p>
        {:else if current.kind === "video"}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video src={fileSrc(current.media_path)} poster={fileSrc(current.thumb_path)} autoplay muted loop playsinline></video>
        {:else if current.kind === "audio"}
          <!-- Not played by itself: moving over tiles would make noise. -->
          <div class="psound">
            {#if current.thumb_path}<img src={fileSrc(current.thumb_path)} alt="" draggable="false" />{/if}
            {#key current.id}
              <audio bind:this={player} src={fileSrc(current.media_path)} controls preload="metadata"></audio>
            {/key}
          </div>
        {:else}
          <img src={fileSrc(current.media_path ?? current.thumb_path)} alt="" draggable="false" />
        {/if}
      </div>
      <div class="pname" title={displayName(current)}>{displayName(current)}</div>
      <div class="pmeta">
        {#if current.width}{current.width}×{current.height}{/if}
        {#if current.kind === "video" || current.kind === "audio"}{current.kind === "audio" ? "sound" : ""} · {formatDuration(current.duration_ms)}{/if}
        {#if current.pinned} · pinned{/if}
        {#if current.on_discord} · on Discord{/if}
      </div>
    {/if}
  </aside>
  </div>

  <footer>
    {#if error}
      <span class="err">{error}</span>
    {:else if makingGif}
      <span>Making the GIF…</span>
    {:else}
      <span><kbd>Enter</kbd> {enterHint}</span>
      {#if current?.kind === "audio"}
        <span><kbd>Ctrl</kbd>+<kbd>Space</kbd> play</span>
      {:else if current?.kind !== "text"}
        <span><kbd>Shift</kbd>+<kbd>Enter</kbd> file</span>
        <span><kbd>Alt</kbd>+<kbd>Enter</kbd> picture</span>
      {/if}
      {#if current?.kind === "video"}<span><kbd>Ctrl</kbd>+<kbd>Enter</kbd> as a GIF</span>{/if}
      {#if finding}<span><kbd>Ctrl</kbd>+<kbd>F</kbd> favorite</span>{:else if current}<span><kbd>Ctrl</kbd>+<kbd>P</kbd> {current.pinned ? "unpin" : "pin"}</span>{/if}
      <span><kbd>Esc</kbd> close</span>
    {/if}
    <span class="grow"></span>
    <button class="opt" class:on={autopaste} onclick={toggleAutopaste} title="After picking, paste it into the app you were in (e.g. the Discord message box)">
      <span class="box">{#if autopaste}<Icon name="check" size={11} />{/if}</span>Paste for me
    </button>
    <button class="opt" class:rec={recording} onclick={() => (recording = !recording)} title="Click, then press the new shortcut">
      {recording ? "Press the new shortcut…" : shown(hotkey)}
    </button>
  </footer>
</div>

<style>
  .picker {
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg-1);
    border: 1px solid var(--line-strong);
  }
  .search {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 16px;
    height: 54px;
    border-bottom: 1px solid var(--line);
    color: var(--text-2);
    flex: none;
  }
  .search input {
    flex: 1;
    background: none;
    border: none;
    outline: none;
    color: var(--text);
    font: 17px var(--font);
  }
  .filters {
    flex: none;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--line);
  }
  .filters button {
    background: none;
    border: 1px solid transparent;
    border-radius: 999px;
    color: var(--text-2);
    font: 12px var(--font);
    padding: 3px 10px;
    cursor: pointer;
  }
  .filters button:hover {
    background: var(--bg-2);
  }
  .filters button.on {
    background: var(--accent-soft);
    color: var(--accent-text);
    border-color: var(--accent-line);
  }
  .tabhint {
    margin-left: auto;
    font-size: 11px;
    color: var(--text-3);
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .preview {
    width: 250px;
    flex: none;
    border-left: 1px solid var(--line);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  .stage {
    flex: 1;
    min-height: 0;
    display: grid;
    place-items: center;
    background: var(--bg);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .stage img,
  .stage video {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }
  .ptext {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow: hidden;
    max-height: 100%;
    color: var(--text-2);
  }
  .pname {
    font-weight: 600;
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pmeta {
    font-size: 11px;
    color: var(--text-3);
  }
  .grid {
    flex: 1;
    overflow-y: auto;
    padding: 10px 12px;
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    grid-auto-rows: 118px;
    gap: 8px;
    align-content: start;
  }
  .label {
    grid-column: 1 / -1;
    height: 18px;
    margin: 2px 2px -6px;
    font-size: 11px;
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  .grid:has(.label) {
    grid-auto-rows: auto;
  }
  .tile {
    position: relative;
    height: 118px;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg);
    overflow: hidden;
    cursor: pointer;
  }
  .tile.sel {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .hit {
    display: block;
    width: 100%;
    height: 100%;
    padding: 0;
    border: none;
    background: none;
    cursor: pointer;
  }
  .star {
    position: absolute;
    top: 4px;
    right: 4px;
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--bg) 80%, transparent);
    color: var(--text);
    cursor: pointer;
    opacity: 0;
  }
  .tile.sel .star,
  .star:focus-visible,
  .star.on {
    opacity: 1;
  }
  .star.on {
    color: var(--accent);
  }
  .tile img,
  .tile video {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  .text {
    display: block;
    padding: 8px;
    font-size: 11px;
    line-height: 1.35;
    color: var(--text-2);
    text-align: left;
    overflow: hidden;
    height: 100%;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .nowave {
    display: grid;
    place-items: center;
    height: 100%;
    color: var(--text-3);
  }
  /* A sound is known by its name, not by its waveform. */
  .sname {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    padding: 4px 30px 8px 6px;
    font-size: 11px;
    line-height: 1.25;
    text-align: left;
    color: var(--text);
    background: linear-gradient(color-mix(in srgb, var(--bg) 85%, transparent), transparent);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    word-break: break-word;
  }
  .psound {
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .psound img {
    width: 100%;
    border-radius: var(--radius-sm);
    background: #000;
  }
  .psound audio {
    width: 100%;
    height: 36px;
  }
  .badge,
  .dc {
    position: absolute;
    bottom: 4px;
    display: flex;
    align-items: center;
    gap: 3px;
    padding: 1px 5px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--bg) 80%, transparent);
    color: var(--text);
    font-size: 10px;
  }
  .badge {
    left: 4px;
  }
  .dc {
    right: 4px;
    color: var(--text-2);
  }
  .empty {
    grid-column: 1 / -1;
    text-align: center;
    color: var(--text-3);
    margin-top: 80px;
  }
  .empty.short {
    margin: 24px 0;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent-text);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  footer {
    flex: none;
    display: flex;
    align-items: center;
    gap: 14px;
    height: 38px;
    padding: 0 12px 0 16px;
    border-top: 1px solid var(--line);
    color: var(--text-3);
    font-size: 12px;
  }
  .grow {
    flex: 1;
  }
  .err {
    color: var(--err);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  kbd {
    font: 11px var(--mono);
    color: var(--text-2);
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 4px;
  }
  .opt {
    display: flex;
    align-items: center;
    gap: 6px;
    background: none;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font: 12px var(--font);
    padding: 3px 6px;
    cursor: pointer;
    white-space: nowrap;
  }
  .opt:hover {
    background: var(--bg-2);
  }
  .opt.rec {
    border-color: var(--accent-line);
    color: var(--accent-text);
  }
  .box {
    width: 13px;
    height: 13px;
    border: 1px solid var(--line-strong);
    border-radius: 3px;
    display: grid;
    place-items: center;
  }
  .opt.on .box {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
  }
  .spin {
    width: 14px;
    height: 14px;
    border: 2px solid var(--line-strong);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.7s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
