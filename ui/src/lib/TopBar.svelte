<script lang="ts">
  import Icon from "./Icon.svelte";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";
  import { store, prompt, toast } from "./store.svelte";
  import { api } from "./api";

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
    { k: "is:", hint: "fav, pinned, untagged, local, synced, recent" },
    { k: "has:", hint: "ocr: text read from the picture" },
  ];
  const VALUES: Record<string, string[]> = {
    type: ["image", "gif", "video", "text", "sound"],
    is: ["fav", "pinned", "untagged", "tagged", "local", "synced", "recent"],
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

  async function saveSearch() {
    const q = store.effectiveQuery;
    if (!q) return toast("Type a search first", "error");
    const name = await prompt("Save search as smart folder", q, { confirmLabel: "Save" });
    if (!name) return;
    await api.saveSearch(name, q);
    await store.refreshSidebar();
    toast("Saved", "success");
  }

  // Everything that brings memes in, behind one button.
  let addBtn: HTMLButtonElement | undefined = $state();
  let menu = $state<{ x: number; y: number } | null>(null);
  let menuClosed = 0;
  const addItems: MenuItem[] = [
    { label: "Import files…", icon: "upload", action: () => onImport(false) },
    { label: "Import a folder…", icon: "folder-plus", action: () => onImport(true) },
    { label: "From a link…", icon: "link", hint: "or Ctrl+V", action: () => onLink() },
    { label: "Text meme…", icon: "text", action: () => onNewText() },
    { label: "From a template…", icon: "layout", action: () => (store.showTemplates = true) },
  ];
  function toggleMenu() {
    // The click that closed the menu must not open it again.
    if (performance.now() - menuClosed < 250) return;
    const r = addBtn!.getBoundingClientRect();
    menu = { x: r.right, y: r.bottom + 6 };
  }

  // Discord as a quiet status light on an icon.
  let dc = $derived.by(() => {
    const d = store.discord;
    if (!d || !d.has_token) return { state: "setup", tip: "Connect Discord: import, sync and links" };
    if (d.sync.last_error) return { state: "bad", tip: `Discord: ${d.sync.last_error}` };
    if (d.sync.running) return { state: "busy", tip: `Discord: ${d.sync.phase.toLowerCase()} ${d.sync.channel}`.trim() };
    if (d.connected) return { state: "ok", tip: "Discord connected. Click for import, sync and backups" };
    return { state: "off", tip: "Discord offline. Click to reconnect" };
  });
</script>

<header>
  <div class="search">
    <Icon name="search" size={15} />
    <input
      id="search"
      type="text"
      placeholder={store.scopeName ? `Search in ${store.scopeName}` : "Search memes, tags and the text in pictures"}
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
      <button class="ghost icon" title="Save this search as a smart folder" aria-label="Save as smart folder" onclick={saveSearch}><Icon name="bookmark" size={14} /></button>
    {:else}
      <kbd class="hint">/</kbd>
    {/if}
  </div>

  <div class="spacer"></div>

  <button class="ghost tool" onclick={() => api.pickerShow()} title="Quick picker: paste a meme into any app ({pickerKey} anywhere)" aria-label="Quick picker"><Icon name="zap" size={16} /></button>
  <button class="ghost tool status {dc.state}" onclick={() => (store.showDiscord = true)} title={dc.tip} aria-label={dc.tip}>
    <span class="lamp"><Icon name="discord" size={17} /><span class="dot"></span></span>{#if dc.state === "setup"}Connect Discord{/if}
  </button>
  <button class="ghost tool" onclick={() => (store.showSettings = true)} title="Settings (Ctrl+,)" aria-label="Settings"><Icon name="settings" size={16} /></button>
  <button class="primary add" bind:this={addBtn} onclick={toggleMenu} aria-haspopup="menu" aria-expanded={menu != null}><Icon name="plus" size={15} />Add memes</button>
</header>

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} right items={addItems} onClose={() => { menu = null; menuClosed = performance.now(); }} />
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    gap: 4px;
    height: 54px;
    padding: 0 14px 0 16px;
  }
  .search {
    flex: 6 1 0;
    min-width: 220px;
    max-width: 640px;
    height: 36px;
    display: flex;
    align-items: center;
    gap: 2px;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 0 4px 0 12px;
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

  .spacer {
    flex: 1 1 0;
    min-width: 8px;
  }
  .tool {
    height: 36px;
    padding: 0 10px;
    border-radius: 8px;
    color: var(--text-2);
  }
  .tool:hover {
    color: var(--text);
  }
  .add {
    height: 36px;
    margin-left: 8px;
    padding: 0 14px 0 11px;
    border-radius: 8px;
  }
  .lamp {
    position: relative;
    display: inline-flex;
  }
  .dot {
    position: absolute;
    right: -3px;
    bottom: -2px;
    border: 2px solid var(--bg);
    box-sizing: content-box;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-3);
  }
  .status.ok .dot,
  .status.busy .dot {
    background: var(--accent);
  }
  .status.busy .dot {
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
