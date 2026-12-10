<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./lib/Icon.svelte";
  import { api, fileSrc, displayName, formatDuration, type ItemSummary } from "./lib/api";

  const COLS = 5;
  const LIMIT = 60;
  const FILTERS = [
    { q: "", label: "All" },
    { q: "is:fav", label: "Favorites" },
    { q: "type:gif", label: "GIFs" },
    { q: "type:video", label: "Videos" },
    { q: "type:image", label: "Pictures" },
    { q: "type:text", label: "Text" },
  ];
  /** Tab / Shift+Tab switches; the choice is kept for next time. */
  let filter = $state(Math.max(0, FILTERS.findIndex((f) => f.q === localStorage.getItem("pickerFilter"))));

  let query = $state("");
  let items = $state<ItemSummary[]>([]);
  let recentCount = $state(0);
  let sel = $state(0);
  let busy = $state(false);
  let error = $state("");
  let hotkey = $state("");
  let autopaste = $state(true);
  let recording = $state(false);
  let input: HTMLInputElement | undefined = $state();
  let grid: HTMLDivElement | undefined = $state();
  let seq = 0;
  let current = $derived(items[sel]);
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function load() {
    const my = ++seq;
    const q = query.trim();
    const f = FILTERS[filter].q;
    try {
      if (!q) {
        // Nothing typed: the memes you use often and lately, then the newest.
        const [recent, newest] = await Promise.all([
          api.search({ query: `is:recent ${f}`, folder_id: null, sort: "frecent", offset: 0, limit: 40 }).then((r) => r.items),
          api.search({ query: f, folder_id: null, sort: "newest", offset: 0, limit: LIMIT }),
        ]);
        if (my !== seq) return;
        const seen = new Set(recent.map((i) => i.id));
        items = [...recent, ...newest.items.filter((i) => !seen.has(i.id))].slice(0, LIMIT);
        recentCount = recent.length;
      } else {
        const r = await api.search({ query: `${q} ${f}`, folder_id: null, sort: "auto", offset: 0, limit: LIMIT });
        if (my !== seq) return;
        items = r.items;
        recentCount = 0;
      }
      sel = 0;
      error = "";
    } catch (e) {
      if (my === seq) error = String(e);
    }
  }

  function onInput() {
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
    } catch {}
    await load();
    await tick();
    input?.focus();
    grid?.scrollTo({ top: 0 });
  }

  function setFilter(i: number) {
    filter = (i + FILTERS.length) % FILTERS.length;
    localStorage.setItem("pickerFilter", FILTERS[filter].q);
    load();
    input?.focus();
  }

  async function pick(i: number, mode: "link" | "file" | "picture") {
    const it = items[i];
    if (!it || busy) return;
    busy = true;
    sel = i;
    try {
      await api.pickerPick(it.id, mode);
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function move(d: number) {
    if (!items.length) return;
    sel = Math.max(0, Math.min(items.length - 1, sel + d));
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
      pick(sel, e.altKey ? "picture" : e.shiftKey ? "file" : "link");
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      move(COLS);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      move(-COLS);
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
    open();
    const un = listen("picker-open", () => open());
    return () => {
      un.then((f) => f());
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
      placeholder="Search your memes…"
      spellcheck="false"
      autocomplete="off"
    />
    {#if busy}<span class="spin"></span>{/if}
  </div>

  <div class="filters">
    {#each FILTERS as f, i (f.label)}
      <button class:on={i === filter} onclick={() => setFilter(i)}>{f.label}</button>
    {/each}
    <span class="tabhint"><kbd>Tab</kbd> switches</span>
  </div>

  <div class="body">
  <div class="grid" bind:this={grid}>
    {#each items as it, i (it.id)}
      {#if i === 0 && recentCount}<div class="label">Recent first</div>{/if}
      <button
        class="tile"
        class:sel={i === sel}
        onpointermove={() => (sel = i)}
        onclick={(e) => pick(i, e.altKey ? "picture" : e.shiftKey ? "file" : "link")}
        title={displayName(it)}
      >
        {#if it.kind === "text"}
          <span class="text">{it.text_preview || it.title}</span>
        {:else}
          <img src={fileSrc(it.thumb_path ?? it.media_path)} alt="" loading="lazy" draggable="false" />
        {/if}
        {#if it.kind === "video"}<span class="badge"><Icon name="video" size={11} />{formatDuration(it.duration_ms)}</span>{/if}
        {#if it.kind === "gif"}<span class="badge">GIF</span>{/if}
        {#if it.on_discord}<span class="dc" title="On Discord: Enter copies the link"><Icon name="link" size={11} /></span>{/if}
      </button>
    {:else}
      <p class="empty">{query.trim() || filter ? "No memes match" : "No memes yet"}</p>
    {/each}
  </div>

  <aside class="preview">
    {#if current}
      <div class="stage">
        {#if current.kind === "text"}
          <p class="ptext">{current.text_preview || current.title}</p>
        {:else if current.kind === "video"}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video src={fileSrc(current.media_path)} poster={fileSrc(current.thumb_path)} autoplay muted loop playsinline></video>
        {:else}
          <img src={fileSrc(current.media_path ?? current.thumb_path)} alt="" draggable="false" />
        {/if}
      </div>
      <div class="pname" title={displayName(current)}>{displayName(current)}</div>
      <div class="pmeta">
        {#if current.width}{current.width}×{current.height}{/if}
        {#if current.kind === "video"} · {formatDuration(current.duration_ms)}{/if}
        {#if current.on_discord} · on Discord{/if}
      </div>
    {/if}
  </aside>
  </div>

  <footer>
    {#if error}
      <span class="err">{error}</span>
    {:else}
      <span><kbd>Enter</kbd> link</span>
      <span><kbd>Shift</kbd>+<kbd>Enter</kbd> file</span>
      <span><kbd>Alt</kbd>+<kbd>Enter</kbd> picture</span>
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
  .tile img {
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
  .badge,
  .dc {
    position: absolute;
    bottom: 4px;
    display: flex;
    align-items: center;
    gap: 3px;
    padding: 1px 5px;
    border-radius: var(--radius-sm);
    background: rgba(0, 0, 0, 0.7);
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
