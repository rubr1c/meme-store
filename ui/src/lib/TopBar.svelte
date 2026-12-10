<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store, prompt, toast, VIEWS } from "./store.svelte";
  import { api, type Sort } from "./api";

  let { onImport, onNewText, onLink }: { onImport: (dir: boolean) => void; onNewText: () => void; onLink: () => void } = $props();

  let value = $state(store.query);
  let pickerKey = $state("Ctrl+Shift+Space");
  api.pickerSettings().then((s) => (pickerKey = s.hotkey.replace(/Super/g, "Win")), () => {});
  let timer: ReturnType<typeof setTimeout> | undefined;

  // Keep the box in sync when something else (e.g. clicking a tag) changes the query.
  $effect(() => {
    if (store.query !== value && document.activeElement?.id !== "search") value = store.query;
  });

  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(() => store.setQuery(value), 140);
    caret = inputEl?.selectionStart ?? value.length;
    active = -1;
  }

  function clear() {
    value = "";
    store.setQuery("");
    document.getElementById("search")?.focus();
  }

  // ---------------------------------------------------------------- suggestions
  let inputEl: HTMLInputElement | undefined = $state();
  let focused = $state(false);
  let caret = $state(0);
  let active = $state(-1);
  let recent = $state<string[]>(JSON.parse(localStorage.getItem("recentSearches") ?? "[]"));

  function remember(q: string) {
    q = q.trim();
    if (!q) return;
    recent = [q, ...recent.filter((r) => r !== q)].slice(0, 8);
    localStorage.setItem("recentSearches", JSON.stringify(recent));
  }

  const KEYS = [
    { k: "tag:", hint: "a tag you added" },
    { k: "folder:", hint: "a folder (and its subfolders)" },
    { k: "type:", hint: "image, gif, video or text" },
    { k: "is:", hint: "fav, untagged, local, synced, recent" },
    { k: "has:", hint: "ocr: text read from the picture" },
  ];
  const VALUES: Record<string, string[]> = {
    type: ["image", "gif", "video", "text"],
    is: ["fav", "untagged", "tagged", "local", "synced", "recent"],
    has: ["ocr", "text"],
  };

  type Sugg = { label: string; hint?: string; insert: string; whole?: boolean };

  /** The word the caret is in (from the last space before it). */
  let token = $derived.by(() => {
    const start = caret === 0 ? 0 : value.lastIndexOf(" ", caret - 1) + 1;
    let end = value.indexOf(" ", caret);
    if (end < 0) end = value.length;
    return { start, end, text: value.slice(start, caret) };
  });

  const quote = (v: string) => (/\s/.test(v) ? `"${v}"` : v);

  let suggestions = $derived.by((): Sugg[] => {
    if (!focused) return [];
    if (!value.trim()) return recent.map((r) => ({ label: r, insert: r, whole: true }));
    const tok = token.text;
    if (!tok || tok.includes('"')) return [];
    const neg = tok.startsWith("-") ? "-" : "";
    const t = tok.slice(neg.length);
    const colon = t.indexOf(":");
    if (colon < 0) {
      const low = t.toLowerCase();
      return KEYS.filter((x) => x.k.startsWith(low) && x.k !== low).map((x) => ({ label: neg + x.k, hint: x.hint, insert: neg + x.k }));
    }
    const key = t.slice(0, colon).toLowerCase();
    const v = t.slice(colon + 1).toLowerCase();
    let names: string[] = [];
    if (key === "tag") names = store.tags.map((x) => x.name);
    else if (key === "folder") names = ["none", ...new Set(store.folders.map((f) => f.name))];
    else names = VALUES[key] ?? [];
    const starts = names.filter((n) => n.toLowerCase().startsWith(v));
    const inside = names.filter((n) => !n.toLowerCase().startsWith(v) && n.toLowerCase().includes(v));
    return [...starts, ...inside]
      .filter((n) => n.toLowerCase() !== v)
      .slice(0, 8)
      .map((n) => ({ label: `${neg}${key}:${n}`, insert: `${neg}${key}:${quote(n)} ` }));
  });

  function accept(sg: Sugg) {
    const start = token.start;
    if (sg.whole) value = sg.insert;
    else value = value.slice(0, start) + sg.insert + value.slice(token.end).replace(/^ /, "");
    const pos = sg.whole ? value.length : start + sg.insert.length;
    active = -1;
    clearTimeout(timer);
    // A key alone ("tag:") waits for its value; anything else searches now.
    if (!sg.insert.endsWith(":")) {
      store.setQuery(value);
      remember(value);
    }
    caret = pos;
    requestAnimationFrame(() => {
      inputEl?.focus();
      inputEl?.setSelectionRange(pos, pos);
    });
  }

  function onSearchKey(e: KeyboardEvent) {
    const list = suggestions;
    if (e.key === "ArrowDown" && list.length) {
      e.preventDefault();
      active = (active + 1) % list.length;
    } else if (e.key === "ArrowUp" && list.length) {
      e.preventDefault();
      active = active <= 0 ? list.length - 1 : active - 1;
    } else if (e.key === "Tab" && list.length && !e.shiftKey) {
      e.preventDefault();
      accept(list[Math.max(0, active)]);
    } else if (e.key === "Enter") {
      if (active >= 0 && list[active]) {
        e.preventDefault();
        accept(list[active]);
        return;
      }
      clearTimeout(timer);
      store.setQuery(value);
      remember(value);
      focused = false;
    } else if (e.key === "Escape" && list.length) {
      e.preventDefault();
      e.stopPropagation();
      focused = false;
    }
  }

  let viewLabel = $derived(store.view === "all" ? "" : (VIEWS.find((v) => v.id === store.view)?.label ?? ""));


  async function saveSearch() {
    const q = store.effectiveQuery;
    if (!q) return toast("Type a search first", "error");
    const name = await prompt("Save search as smart folder", q, { confirmLabel: "Save" });
    if (!name) return;
    await api.saveSearch(name, q);
    await store.refreshSidebar();
    toast("Saved", "success");
  }

  const sorts: { id: Sort; label: string }[] = [
    { id: "auto", label: "Best match / newest" },
    { id: "newest", label: "Recently added" },
    { id: "oldest", label: "Oldest added" },
    { id: "posted_newest", label: "Newest original" },
    { id: "posted_oldest", label: "Oldest original" },
    { id: "title", label: "Name" },
    { id: "largest", label: "Largest" },
    { id: "most_used", label: "Most used" },
    { id: "random", label: "Random" },
  ];

  // Discord as a quiet status light, not a big button.
  let dc = $derived.by(() => {
    const d = store.discord;
    if (!d || !d.has_token) return { state: "off", label: "Discord", tip: "Connect Discord: import, sync and links" };
    if (d.sync.last_error) return { state: "bad", label: "Discord", tip: `Discord: ${d.sync.last_error}` };
    if (d.sync.running) return { state: "busy", label: "Syncing", tip: `Discord: ${d.sync.phase.toLowerCase()} ${d.sync.channel}`.trim() };
    if (d.connected) return { state: "ok", label: "Discord", tip: "Discord connected. Click for import, sync and backups" };
    return { state: "off", label: "Discord", tip: "Discord offline. Click to reconnect" };
  });
</script>

<header>
  <div class="brand">
    <!-- Same symbol as the app icon: an archive box whose front is an M. -->
    <svg class="mark" viewBox="186 236 652 552" aria-hidden="true">
      <g fill="currentColor" stroke="currentColor" stroke-width="28" stroke-linejoin="round">
        <path d="M200 250H824V364H200Z" />
        <path d="M226 426H372L512 566L652 426H798V774H652V640L512 752L372 640V774H226Z" />
      </g>
    </svg>
    <span class="name">Meme Store</span>
    <span class="tag">archive</span>
  </div>

  <div class="search">
    <Icon name="search" size={15} />
    {#if viewLabel}
      <span class="viewchip" title="Searching in {viewLabel} only">
        {viewLabel}
        <button class="ghost icon" title="Search all memes" aria-label="Search all memes" onclick={() => store.setView("all")}><Icon name="x" size={11} /></button>
      </span>
    {/if}
    <input
      id="search"
      type="text"
      placeholder={viewLabel ? `Search ${viewLabel.toLowerCase()}…` : "Search text in memes, tags, names…  try tag:cat type:video is:fav"}
      autocomplete="off"
      spellcheck="false"
      bind:this={inputEl}
      bind:value
      oninput={onInput}
      onfocus={() => { focused = true; caret = inputEl?.selectionStart ?? value.length; }}
      onblur={() => setTimeout(() => { focused = false; active = -1; if (store.query) remember(store.query); }, 120)}
      onclick={() => (caret = inputEl?.selectionStart ?? value.length)}
      onkeyup={(e) => { if (e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "Home" || e.key === "End") caret = inputEl?.selectionStart ?? value.length; }}
      onkeydown={onSearchKey}
    />
    {#if suggestions.length}
      <div class="sugg" role="listbox">
        {#each suggestions as sg, i (sg.label + i)}
          <button class:active={i === active} role="option" aria-selected={i === active}
            onmousedown={(e) => { e.preventDefault(); accept(sg); }}>
            {#if sg.whole}<Icon name="clock" size={12} />{/if}
            <span class="sl">{sg.label}</span>
            {#if sg.hint && !sg.whole}<span class="faint">{sg.hint}</span>{/if}
          </button>
        {/each}
        <div class="sfoot faint"><kbd>Tab</kbd> completes · <kbd>↑</kbd> <kbd>↓</kbd> choose</div>
      </div>
    {/if}
    {#if value}
      <button class="ghost icon" title="Clear search" aria-label="Clear search" onclick={clear}><Icon name="x" size={14} /></button>
    {:else}
      <kbd class="hint">/</kbd>
    {/if}
    <button class="ghost icon" title="Save as smart folder" aria-label="Save as smart folder" onclick={saveSearch}><Icon name="bookmark" size={14} /></button>
  </div>

  <div class="view">
    <select bind:value={store.sort} onchange={() => store.search()} title="Sort" aria-label="Sort">
      {#each sorts as s (s.id)}
        <option value={s.id}>{s.label}</option>
      {/each}
    </select>
    {#if store.sort === "random"}
      <button class="ghost icon" title="Shuffle again" aria-label="Shuffle again" onclick={() => store.reshuffle()}><Icon name="refresh" size={14} /></button>
    {/if}
    <button class="ghost icon" title={store.layout === "grid" ? "Rows: show whole memes" : "Squares"} aria-label="Switch layout"
      onclick={() => store.setLayout(store.layout === "grid" ? "rows" : "grid")}><Icon name={store.layout === "grid" ? "image" : "grid"} size={14} /></button>
    <label class="size" title="Tile size">
      <Icon name="grid" size={13} />
      <input
        type="range"
        min="110"
        max="360"
        step="10"
        aria-label="Tile size"
        bind:value={store.tileSize}
        oninput={() => localStorage.setItem("tileSize", String(store.tileSize))}
      />
    </label>
  </div>

  <div class="spacer"></div>

  <button class="ghost status {dc.state}" onclick={() => (store.showDiscord = true)} title={dc.tip}>
    <span class="dot"></span>
    <Icon name="discord" size={14} />{dc.label}
  </button>
  <button class="ghost icon" onclick={() => (store.showSettings = true)} title="Settings (Ctrl+,)" aria-label="Settings"><Icon name="settings" size={15} /></button>
  <span class="divider"></span>
  <button class="ghost" onclick={() => api.pickerShow()} title="Quick picker: search and paste a meme from any app. Press {pickerKey} anywhere (change it in the picker)"><Icon name="search" size={15} />Picker</button>
  <button class="ghost" onclick={onLink} title="Download a meme from a link: X / Twitter, YouTube, Instagram, TikTok, Reddit, picture or video links… (or just press Ctrl+V)"><Icon name="link" size={15} />Link</button>
  <button class="ghost" onclick={onNewText} title="Save a copypasta / text meme"><Icon name="text" size={15} />New text</button>
  <button onclick={() => onImport(true)} title="Import a folder (keeps subfolders)"><Icon name="folder-plus" size={15} />Import folder</button>
  <button class="primary" onclick={() => onImport(false)} title="Import files"><Icon name="upload" size={15} />Import files</button>
</header>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 52px;
    padding: 0 12px 0 14px;
    background: var(--bg-1);
    border-bottom: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 218px;
    flex: none;
  }
  .mark {
    width: 20px;
    height: 17px;
    color: var(--accent);
    flex: none;
  }
  .name {
    font-weight: 650;
    font-size: 14px;
    letter-spacing: -0.01em;
  }
  .tag {
    font: 500 10px/1 var(--mono);
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.08em;
    padding-top: 2px;
  }
  .search {
    flex: 5 1 0;
    min-width: 220px;
    max-width: 720px;
    height: 34px;
    display: flex;
    align-items: center;
    gap: 2px;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 0 4px 0 11px;
    color: var(--text-3);
    transition: border-color 0.12s var(--ease);
  }
  .search:hover {
    border-color: var(--line-strong);
  }
  .search:focus-within {
    border-color: var(--accent-line);
    color: var(--text-2);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    padding: 7px 6px;
    color: var(--text);
  }
  .search input::placeholder {
    color: var(--text-3);
  }
  .search .hint {
    margin-right: 4px;
  }
  .search {
    position: relative;
  }
  .viewchip {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    height: 22px;
    padding: 0 0 0 8px;
    margin-left: 6px;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    color: var(--accent-text);
    font-size: 12px;
    white-space: nowrap;
  }
  .viewchip button {
    padding: 2px 4px;
    color: inherit;
  }
  .sugg {
    position: absolute;
    top: calc(100% + 4px);
    left: 0;
    right: 0;
    z-index: 60;
    background: var(--bg-1);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    box-shadow: 0 12px 32px rgba(8, 9, 10, 0.5);
    padding: 4px;
  }
  .sugg button {
    width: 100%;
    background: transparent;
    border: none;
    justify-content: flex-start;
    gap: 10px;
    padding: 6px 8px;
    color: var(--text);
  }
  .sugg button.active,
  .sugg button:hover:not(:disabled) {
    background: var(--bg-2);
  }
  .sugg .sl {
    font-family: var(--mono);
    font-size: 12px;
  }
  .sfoot {
    font-size: 11px;
    padding: 4px 8px 2px;
    border-top: 1px solid var(--line);
    margin-top: 4px;
  }

  .view {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .view select {
    height: 30px;
    padding: 0 8px;
    font-size: 12px;
    color: var(--text-2);
    background: transparent;
    cursor: pointer;
  }
  .view select:hover {
    color: var(--text);
  }
  .size {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-3);
    padding: 0 4px;
  }
  .size input {
    width: 84px;
  }
  .spacer {
    flex: 1 1 0;
    min-width: 8px;
  }
  .divider {
    width: 1px;
    height: 20px;
    background: var(--line);
    margin: 0 2px;
  }
  .status {
    font-size: 12px;
    color: var(--text-2);
    padding: 5px 9px;
    gap: 6px;
  }
  .status:hover {
    color: var(--text);
  }
  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-3);
  }
  .status.ok .dot {
    background: var(--accent);
  }
  .status.busy .dot {
    background: var(--accent);
    animation: pulse 0.9s ease-in-out infinite alternate;
  }
  .status.bad .dot {
    background: var(--warn);
  }
  .status.bad {
    color: var(--warn);
  }
  @keyframes pulse {
    to {
      opacity: 0.25;
    }
  }
</style>
