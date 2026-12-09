<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./lib/Icon.svelte";
  import { api, fileSrc, displayName, formatDuration, type ItemSummary } from "./lib/api";

  const COLS = 5;
  const LIMIT = 60;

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
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function load() {
    const my = ++seq;
    const q = query.trim();
    try {
      if (!q) {
        // Nothing typed: what you picked lately, then the newest memes.
        const [recent, newest] = await Promise.all([
          api.pickerRecent(),
          api.search({ query: "", folder_id: null, sort: "newest", offset: 0, limit: LIMIT }),
        ]);
        if (my !== seq) return;
        const seen = new Set(recent.map((i) => i.id));
        items = [...recent, ...newest.items.filter((i) => !seen.has(i.id))].slice(0, LIMIT);
        recentCount = recent.length;
      } else {
        const r = await api.search({ query: q, folder_id: null, sort: "auto", offset: 0, limit: LIMIT });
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

  async function pick(i: number, asFile: boolean) {
    const it = items[i];
    if (!it || busy) return;
    busy = true;
    sel = i;
    try {
      await api.pickerPick(it.id, asFile ? "file" : "link");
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
    } else if (e.key === "Enter") {
      e.preventDefault();
      pick(sel, e.shiftKey);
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

  <div class="grid" bind:this={grid}>
    {#each items as it, i (it.id)}
      {#if i === 0 && recentCount}<div class="label">Recent first</div>{/if}
      <button
        class="tile"
        class:sel={i === sel}
        onpointermove={() => (sel = i)}
        onclick={(e) => pick(i, e.shiftKey)}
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
      <p class="empty">{query.trim() ? "No memes match" : "No memes yet"}</p>
    {/each}
  </div>

  <footer>
    {#if error}
      <span class="err">{error}</span>
    {:else}
      <span><kbd>Enter</kbd> {autopaste ? "paste" : "copy"} link</span>
      <span><kbd>Shift</kbd>+<kbd>Enter</kbd> {autopaste ? "paste" : "copy"} file</span>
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
