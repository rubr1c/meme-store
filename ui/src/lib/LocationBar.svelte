<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store, actions, VIEWS, KINDS } from "./store.svelte";
  import type { Kind, Sort } from "./api";

  // Where you are: the folder path (each part clickable) or the view name.
  let crumbs = $derived.by(() => {
    if (store.folderId == null) return [];
    const out: { id: number; name: string }[] = [];
    let cur = store.folderById.get(store.folderId);
    for (let guard = 0; cur && guard < 32; guard++) {
      out.unshift({ id: cur.id, name: cur.name });
      cur = cur.parent_id == null ? undefined : store.folderById.get(cur.parent_id);
    }
    return out;
  });
  let viewName = $derived(VIEWS.find((v) => v.id === store.view)?.label ?? "All memes");
  let n = $derived(store.selected.size);
  // One clicked meme has its actions in the panel on the right; the bar changes for a real pick.
  let choosing = $derived(store.picking || n > 1);
  let scoped = $derived(store.view !== "all" || store.folderId != null || store.kind != null);
  // Words typed (not only filters like `type:gif`): the search can also go by what pictures show.
  let hasWords = $derived(store.query.split(/\s+/).some((w) => w && !w.startsWith("-") && !/^[a-z]+:/i.test(w)));

  let sorts = $derived<{ id: Sort; label: string }[]>([
    { id: "auto", label: store.query.trim() ? "Best match" : "Default order" },
    { id: "newest", label: "Recently added" },
    { id: "oldest", label: "Oldest added" },
    { id: "posted_newest", label: "Newest original" },
    { id: "posted_oldest", label: "Oldest original" },
    { id: "title", label: "Name" },
    { id: "largest", label: "Largest" },
    { id: "most_used", label: "Most used" },
    { id: "random", label: "Random" },
  ]);

  let viewOpen = $state(false);
  let viewEl: HTMLDivElement | undefined = $state();
  function closeView(e: Event) {
    if (!viewOpen) return;
    if (e instanceof KeyboardEvent ? e.key === "Escape" : !viewEl?.contains(e.target as Node)) {
      viewOpen = false;
      if (e instanceof KeyboardEvent) e.stopPropagation();
    }
  }
</script>

<svelte:window onpointerdowncapture={closeView} onkeydowncapture={closeView} />

<div class="bar">
  <div class="where">
    {#if crumbs.length}
      <button class="ghost crumb" onclick={() => store.setView("all")}>All</button>
      {#each crumbs as c, i (c.id)}
        <span class="sep">›</span>
        <button class="ghost crumb" class:last={i === crumbs.length - 1} onclick={() => store.setFolder(c.id)}>
          {#if i === crumbs.length - 1}<Icon name="folder" size={13} />{/if}{c.name}
        </button>
      {/each}
    {:else if store.like}
      <span class="crumb last like" title={store.like.name}><Icon name="eye" size={13} />Looks like “{store.like.name}”</span>
      <button class="ghost icon unlike" onclick={() => store.setView("all")} title="Back to all memes" aria-label="Back to all memes"><Icon name="x" size={12} /></button>
    {:else}
      <span class="crumb last">{viewName}</span>
    {/if}
    <span class="faint count">{store.total.toLocaleString()}</span>
    {#if store.visionReady && hasWords && !store.like}
      <button class="ghost look" class:on={store.look} aria-pressed={store.look} onclick={() => store.setLook(!store.look)}
        title={store.look ? "Showing memes whose picture shows this. Click to search the words again." : "Find memes that show this, whatever is written on them"}>
        <Icon name="eye" size={13} /><span>By look</span>
      </button>
    {/if}
    {#if store.byLook && !store.look && !store.like}
      <span class="fuzzy" title="No meme has these words, so these are the memes whose picture shows them">No words matched · showing what looks like it</span>
    {/if}
    {#if store.fuzzy}
      <span class="fuzzy" title="Nothing matched exactly, so these are memes whose text matches give or take a letter (text read from pictures often has small mistakes)">No exact matches · close ones</span>
    {/if}
    {#if scoped && store.query.trim()}
      <button class="ghost everywhere" onclick={() => store.setView("all")} title="Search all memes instead">Search everywhere</button>
    {/if}
  </div>
  {#if choosing && n === 0}
    <div class="sel">
      <span class="muted">Click memes to tick them · Shift+click ticks everything in between</span>
      <button class="ghost" onclick={() => store.clearSelection()} title="Leave select mode (Esc)">Done</button>
    </div>
  {:else if choosing}
    <div class="sel">
      <span>{n} selected</span>
      {#if store.view === "trash"}
        <button onclick={() => actions.restore(store.selectedIds)} title="Put back where they were"><Icon name="refresh" size={13} />Restore</button>
        <button class="danger" onclick={() => actions.deleteForever(store.selectedIds)} title="Delete for good (Del)"><Icon name="trash" size={13} />Delete for good</button>
      {:else}
      <button onclick={() => actions.openPicker("move", store.selectedIds)} title="Move to another folder (M)"><Icon name="folder" size={13} />Move</button>
      <button onclick={() => actions.openPicker("add", store.selectedIds)} title="Also put in other folders, one copy of the file (A)"><Icon name="folder-plus" size={13} />Add to</button>
      {/if}
      {#if store.folderId != null}
        <button onclick={() => actions.removeFromFolder(store.selectedIds, store.folderId!)} title="Take out of this folder only"><Icon name="x" size={13} />Remove</button>
      {/if}
      <button class="ghost" onclick={() => store.clearSelection()} title="Clear selection (Esc)">Clear</button>
    </div>
  {:else}
    <div class="kinds" role="group" aria-label="Type">
      {#each KINDS as k (k.label)}
        <button class="ghost" class:on={store.kind === k.id} aria-pressed={store.kind === k.id} onclick={() => store.setKind(k.id)}>{k.label}</button>
      {/each}
    </div>
    <select class="kindsel" aria-label="Type" title="Type" value={store.kind ?? ""} onchange={(e) => store.setKind((e.currentTarget.value || null) as Kind | null)}>
      {#each KINDS as k (k.label)}
        <option value={k.id ?? ""}>{k.id ? k.label : "All types"}</option>
      {/each}
    </select>
    <div class="tools">
      {#if store.view === "trash"}
        <button class="danger" disabled={!store.items.length} onclick={() => actions.emptyTrash()} title="Memes here are deleted for good after 30 days"><Icon name="trash" size={13} />Empty trash</button>
      {:else if store.view === "local" && store.folderId == null && store.items.length}
        <button class="ghost accent" onclick={() => actions.uploadMissing()} title="Send these to the vault now. Failed ones are tried again; files over the limit go up as a smaller copy"><Icon name="upload" size={13} />Upload now</button>
      {:else if store.view === "untagged" && store.items.length}
        <button class="ghost accent" onclick={() => (store.tagMode = true)} title="Go through these memes one by one and tag them (Shift+T)"><Icon name="tag" size={13} />Tag one by one</button>
      {/if}
      <select bind:value={store.sort} onchange={() => store.search()} title="Sort" aria-label="Sort">
        {#each sorts as x (x.id)}
          <option value={x.id}>{x.label}</option>
        {/each}
      </select>
      {#if store.sort === "random"}
        <button class="ghost icon" title="Shuffle again" aria-label="Shuffle again" onclick={() => store.reshuffle()}><Icon name="refresh" size={14} /></button>
      {/if}
      <div class="view" bind:this={viewEl}>
        <button class="ghost icon" class:on={viewOpen} title="Layout and size (Ctrl+scroll changes the size)" aria-label="Layout and size" aria-expanded={viewOpen} onclick={() => (viewOpen = !viewOpen)}><Icon name="sliders" size={15} /></button>
        {#if viewOpen}
          <div class="pop">
            <div class="seg">
              <button class:on={store.layout === "grid"} onclick={() => store.setLayout("grid")}><Icon name="grid" size={13} />Squares</button>
              <button class:on={store.layout === "rows"} onclick={() => store.setLayout("rows")}><Icon name="image" size={13} />Whole memes</button>
            </div>
            <label>
              <span class="muted">Size</span>
              <input type="range" min="110" max="360" step="10" aria-label="Meme size" value={store.tileSize} oninput={(e) => store.setTileSize(Number(e.currentTarget.value))} />
            </label>
          </div>
        {/if}
      </div>
      {#if store.items.length}
        <button class="ghost" onclick={() => store.startPicking()} title="Tick several memes with plain clicks, gaps allowed (or Ctrl+click)"><Icon name="check" size={13} />Select</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .like {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .unlike {
    width: 22px;
    height: 22px;
  }
  .look {
    height: 24px;
    margin-left: 8px;
    padding: 0 8px;
    gap: 5px;
    font-size: 12px;
    flex: none;
    border: 1px solid var(--border);
  }
  .look.on {
    background: var(--accent-soft);
    border-color: var(--accent-line);
    color: var(--accent-text);
  }
  .fuzzy {
    font-size: 12px;
    color: var(--warn);
    margin-left: 8px;
  }
  .bar {
    container-type: inline-size;
    position: relative;
    z-index: 6;
    display: flex;
    align-items: center;
    gap: 12px;
    height: 42px;
    padding: 0 12px 0 16px;
    border-bottom: 1px solid var(--line);
    background: var(--bg);
    flex: none;
  }
  .sel,
  .tools {
    margin-left: auto;
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: none;
  }
  .kinds {
    display: flex;
    gap: 2px;
    flex: none;
  }
  .kinds button,
  .tools > button,
  .tools select,
  .kindsel {
    height: 28px;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .kinds button {
    padding: 0 10px;
    border-radius: 14px;
  }
  .kinds button:hover {
    color: var(--text);
  }
  .kinds button.on {
    background: var(--bg-3);
    color: var(--text);
  }
  .tools > button.accent {
    color: var(--accent-text);
  }
  .tools > button.danger {
    color: var(--err);
  }
  .tools > button,
  .view > button {
    height: 28px;
    padding: 0 9px;
  }
  .tools select,
  .kindsel {
    padding: 0 4px;
    background: transparent;
    border-color: transparent;
    cursor: pointer;
  }
  .tools select:hover,
  .tools > button:hover {
    color: var(--text);
  }
  .tools select option,
  .kindsel option {
    background: var(--bg-2);
  }
  .kindsel {
    display: none;
  }
  .view {
    position: relative;
    color: var(--text-2);
  }
  .view > button.on {
    background: var(--bg-2);
    color: var(--text);
  }
  .pop {
    position: absolute;
    right: 0;
    top: calc(100% + 6px);
    width: 250px;
    padding: 12px;
    display: grid;
    gap: 12px;
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: 8px;
    box-shadow: 0 12px 40px var(--shadow);
  }
  .pop .seg button {
    flex: 1;
    justify-content: center;
    font-size: 12px;
    padding: 6px 4px;
  }
  .pop label {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 12px;
  }
  .pop input {
    flex: 1;
    min-width: 0;
  }
  .everywhere {
    height: 24px;
    margin-left: 8px;
    padding: 0 6px;
    font-size: 12px;
    color: var(--accent-text);
  }
  @container (max-width: 680px) {
    .look span {
      display: none;
    }
    .kinds {
      display: none;
    }
    .kindsel {
      display: block;
    }
  }
  @container (max-width: 460px) {
    .kindsel,
    .tools select {
      width: 78px;
    }
  }
  .where {
    display: flex;
    align-items: center;
    gap: 1px;
    min-width: 0;
    overflow: hidden;
  }
  .crumb {
    padding: 3px 6px;
    font-size: 13px;
    color: var(--text-2);
    gap: 6px;
    white-space: nowrap;
  }
  .crumb.last {
    color: var(--text);
    font-weight: 600;
  }
  .crumb.last :global(svg) {
    color: var(--accent);
  }
  span.crumb {
    padding: 3px 0;
  }
  .sep {
    color: var(--text-3);
    font-family: var(--mono);
  }
  .count {
    font: 11px var(--mono);
    margin-left: 8px;
  }
  .sel {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    flex: none;
  }
  .sel > span:first-child:not(.muted) {
    font: 600 11px var(--mono);
    color: var(--accent-text);
    margin-right: 4px;
  }
  .sel button {
    height: 26px;
    padding: 0 9px;
    font-size: 12px;
    gap: 5px;
  }
</style>
