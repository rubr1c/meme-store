<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store, actions, VIEWS } from "./store.svelte";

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
</script>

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
    {:else}
      <span class="crumb last">{viewName}</span>
    {/if}
    <span class="faint count">{store.total.toLocaleString()}</span>
    {#if store.fuzzy}
      <span class="fuzzy" title="Nothing matched exactly, so these are memes whose text matches give or take a letter (text read from pictures often has small mistakes)">No exact matches · close ones</span>
    {/if}
  </div>
  {#if store.picking && n === 0}
    <div class="sel">
      <span class="muted">Click memes to tick them · Shift+click ticks everything in between</span>
      <button class="ghost" onclick={() => store.clearSelection()} title="Leave select mode (Esc)">Done</button>
    </div>
  {:else if n > 0}
    <div class="sel">
      <span>{n} selected</span>
      {#if n === 1 && !store.picking}
        <button class="ghost" onclick={() => store.startPicking()} title="Pick more memes with plain clicks, gaps allowed (or Ctrl+click)"><Icon name="check" size={13} />Select more</button>
      {/if}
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
  {:else if store.items.length}
    <div class="sel">
      {#if store.view !== "trash"}
        <button class="ghost" class:accent={store.view === "untagged"} onclick={() => (store.tagMode = true)} title="Go through these memes one by one and tag them (Shift+T)"><Icon name="tag" size={13} />Tag one by one</button>
      {/if}
      {#if store.view === "trash"}
        <span class="faint">Memes here are deleted for good after 30 days</span>
        <button class="danger" onclick={() => actions.emptyTrash()}><Icon name="trash" size={13} />Empty trash</button>
      {/if}
      <button class="ghost" onclick={() => store.startPicking()} title="Tick several memes with plain clicks, gaps allowed (or Ctrl+click)"><Icon name="check" size={13} />Select</button>
    </div>
  {/if}
</div>

<style>
  .accent {
    color: var(--accent-text);
  }
  .fuzzy {
    font-size: 12px;
    color: var(--warn);
    margin-left: 8px;
  }
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    height: 40px;
    padding: 0 12px 0 16px;
    border-bottom: 1px solid var(--line);
    background: var(--bg);
    flex: none;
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
    margin-left: 10px;
    padding: 1px 6px;
    border-radius: 3px;
    background: var(--bg-2);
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
