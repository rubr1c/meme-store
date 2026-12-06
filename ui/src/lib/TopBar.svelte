<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store, prompt, toast } from "./store.svelte";
  import { api, type Sort } from "./api";

  let { onImport, onNewText }: { onImport: (dir: boolean) => void; onNewText: () => void } = $props();

  let value = $state(store.query);
  let timer: ReturnType<typeof setTimeout> | undefined;

  // Keep the box in sync when something else (e.g. clicking a tag) changes the query.
  $effect(() => {
    if (store.query !== value && document.activeElement?.id !== "search") value = store.query;
  });

  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(() => store.setQuery(value), 140);
  }

  function clear() {
    value = "";
    store.setQuery("");
    document.getElementById("search")?.focus();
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

  const sorts: { id: Sort; label: string }[] = [
    { id: "auto", label: "Best match / newest" },
    { id: "newest", label: "Recently added" },
    { id: "oldest", label: "Oldest added" },
    { id: "posted_newest", label: "Newest original" },
    { id: "posted_oldest", label: "Oldest original" },
    { id: "title", label: "Name" },
    { id: "largest", label: "Largest" },
    { id: "random", label: "Random" },
  ];
</script>

<header>
  <div class="brand"><span class="logo">M</span>Meme Store</div>

  <div class="search">
    <Icon name="search" />
    <input
      id="search"
      type="text"
      placeholder="Search text in memes, tags, names…  try tag:cat type:video is:fav"
      autocomplete="off"
      spellcheck="false"
      bind:value
      oninput={onInput}
      onkeydown={(e) => {
        if (e.key === "Enter") {
          clearTimeout(timer);
          store.setQuery(value);
        }
      }}
    />
    {#if value}
      <button class="ghost icon" title="Clear" onclick={clear}><Icon name="x" size={14} /></button>
    {/if}
    <button class="ghost icon" title="Save as smart folder" onclick={saveSearch}><Icon name="bookmark" size={14} /></button>
  </div>

  <select bind:value={store.sort} onchange={() => store.search()} title="Sort">
    {#each sorts as s (s.id)}
      <option value={s.id}>{s.label}</option>
    {/each}
  </select>

  <input
    class="size"
    type="range"
    min="110"
    max="360"
    step="10"
    bind:value={store.tileSize}
    oninput={() => localStorage.setItem("tileSize", String(store.tileSize))}
    title="Tile size"
  />

  <div class="spacer"></div>
  <button onclick={() => (store.showDiscord = true)} title="Discord import, sync and links">
    <Icon name="discord" />Discord
    {#if store.discord?.connected}
      <span class="dot" class:busy={store.discord.sync.running} class:bad={!!store.discord.sync.last_error}></span>
    {/if}
  </button>
  <button onclick={onNewText} title="Save a copypasta / text meme"><Icon name="text" />New text</button>
  <button onclick={() => onImport(true)} title="Import a folder (keeps subfolders)"><Icon name="folder-plus" />Import folder</button>
  <button class="primary" onclick={() => onImport(false)}><Icon name="upload" />Import files</button>
</header>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    background: var(--bg-1);
    border-bottom: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 700;
    font-size: 15px;
    width: 214px;
  }
  .logo {
    width: 26px;
    height: 26px;
    border-radius: 8px;
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent), var(--accent-2));
    font-family: Impact, sans-serif;
    font-size: 17px;
    color: white;
    text-shadow: 0 0 2px black;
  }
  .search {
    flex: 1;
    max-width: 640px;
    display: flex;
    align-items: center;
    gap: 2px;
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 0 4px 0 10px;
    color: var(--text-3);
  }
  .search:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .search input {
    flex: 1;
    border: none;
    background: transparent;
    box-shadow: none;
    padding: 8px 6px;
    color: var(--text);
  }
  .size {
    width: 100px;
    accent-color: var(--accent);
  }
  .spacer {
    flex: 1;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ok);
  }
  .dot.busy {
    background: var(--accent);
    animation: pulse 1s ease-in-out infinite alternate;
  }
  .dot.bad {
    background: var(--warn);
  }
  @keyframes pulse {
    to {
      opacity: 0.3;
    }
  }
</style>
