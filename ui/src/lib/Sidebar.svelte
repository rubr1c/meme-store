<script lang="ts">
  import Icon from "./Icon.svelte";
  import FolderNode from "./FolderNode.svelte";
  import { store, VIEWS, prompt, confirm, toast, actions, type View } from "./store.svelte";
  import { api, type Folder } from "./api";
  import { dragState } from "./drag.svelte";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";

  const icons: Record<View, string> = {
    all: "grid",
    recent: "clock",
    fav: "star",
    image: "image",
    gif: "gif",
    video: "video",
    text: "text",
    untagged: "tag",
    unfiled: "inbox",
    local: "upload",
    trash: "trash",
  };

  function count(v: View): number | undefined {
    const s = store.info?.stats;
    if (!s) return undefined;
    return { all: s.items, recent: undefined, fav: s.favorites, image: s.images, gif: s.gifs, video: s.videos, text: s.texts, untagged: s.untagged, unfiled: s.unfiled, local: s.items - s.on_discord, trash: s.trashed || undefined }[v];
  }

  let children = $derived.by(() => {
    const map = new Map<number | null, Folder[]>();
    for (const f of store.folders) {
      const k = f.parent_id ?? null;
      if (!map.has(k)) map.set(k, []);
      map.get(k)!.push(f);
    }
    return map;
  });

  let folderFilter = $state("");
  /** Folders whose path matches the filter, as a flat list. */
  let filteredFolders = $derived.by(() => {
    const words = folderFilter.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return null;
    return store.folders
      .filter((f) => {
        const path = store.folderPath(f.id).toLowerCase();
        return words.every((w) => path.includes(w));
      })
      .sort((a, b) => store.folderPath(a.id).localeCompare(store.folderPath(b.id)));
  });
  let anyOpen = $derived(Object.values(store.openFolders).some(Boolean));
  let rootOver = $derived(dragState.active && dragState.overFolder === "root");

  let tagFilter = $state("");
  let showAllTags = $state(false);
  let shownTags = $derived.by(() => {
    const f = tagFilter.trim().toLowerCase();
    const list = f ? store.tags.filter((t) => t.name.includes(f)) : store.tags;
    return showAllTags || f ? list.slice(0, 500) : list.slice(0, 40);
  });

  async function newFolder(parent: number | null = null) {
    const name = await prompt(parent == null ? "New folder" : "New subfolder", "", { confirmLabel: "Create" });
    if (!name) return;
    try {
      const id = await api.createFolder(name, parent);
      await store.refreshSidebar();
      store.setFolder(id);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  function folderMenu(e: MouseEvent, f: Folder) {
    e.preventDefault();
    menu = {
      x: e.clientX,
      y: e.clientY,
      items: [
        { label: "Show memes", icon: "folder", action: () => store.setFolder(f.id) },
        { label: "New subfolder", icon: "folder-plus", action: () => newFolder(f.id) },
        {
          label: "Rename",
          action: async () => {
            const name = await prompt("Rename folder", f.name, { confirmLabel: "Rename" });
            if (name && name !== f.name) {
              await api.renameFolder(f.id, name);
              await store.refreshSidebar();
            }
          },
        },
        { label: "Move into another folder…", action: () => actions.openPicker("folder", [f.id]) },
        {
          label: "Move to top level",
          disabled: f.parent_id == null,
          action: async () => {
            await api.moveFolder(f.id, null);
            await store.refreshSidebar();
          },
        },
        { separator: true },
        {
          label: "Delete folder",
          icon: "trash",
          danger: true,
          action: async () => {
            const ok = await confirm(
              `Delete “${f.name}”?`,
              f.parent_id == null
                ? "Subfolders move to the top level. Memes that are only in this folder become unfiled. No memes are deleted, and Discord links are kept."
                : `Memes and subfolders inside move up into “${store.folderById.get(f.parent_id)?.name ?? "the parent"}”. No memes are deleted, and Discord links are kept.`,
              { confirmLabel: "Delete folder", danger: true },
            );
            if (!ok) return;
            await api.deleteFolder(f.id);
            if (store.folderId === f.id) store.setFolder(f.parent_id);
            await store.refreshAll();
          },
        },
      ],
    };
  }

  function tagMenu(e: MouseEvent, t: { id: number; name: string }) {
    e.preventDefault();
    menu = {
      x: e.clientX,
      y: e.clientY,
      items: [
        { label: `Search tag:${t.name}`, icon: "search", action: () => store.setQuery(tagQuery(t.name)) },
        {
          label: "Rename / merge…",
          action: async () => {
            const name = await prompt("Rename tag", t.name, {
              confirmLabel: "Rename",
              message: "If another tag already has this name, the two are merged.",
            });
            if (name && name !== t.name) {
              await api.renameTag(t.id, name);
              await store.refreshAll();
            }
          },
        },
        {
          label: "Delete tag",
          icon: "trash",
          danger: true,
          action: async () => {
            if (await confirm(`Delete tag “${t.name}”?`, "It's removed from every meme. The memes stay.", { confirmLabel: "Delete tag", danger: true })) {
              await api.deleteTag(t.id);
              await store.refreshAll();
            }
          },
        },
      ],
    };
  }

  function tagQuery(name: string) {
    return name.includes(" ") ? `tag:"${name}"` : `tag:${name}`;
  }

  function savedMenu(e: MouseEvent, s: { id: number; name: string }) {
    e.preventDefault();
    menu = {
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: "Delete smart folder",
          icon: "trash",
          danger: true,
          action: async () => {
            await api.deleteSavedSearch(s.id);
            await store.refreshSidebar();
          },
        },
      ],
    };
  }

  function runSaved(q: string) {
    store.view = "all";
    store.folderId = null;
    store.setQuery(q);
  }
</script>

<aside>
  {#snippet viewRow(v: (typeof VIEWS)[number])}
    <button
      class="row"
      class:active={store.view === v.id && store.folderId == null}
      onclick={() => store.setView(v.id)}
      data-drop-folder={v.id === "unfiled" ? "none" : undefined}
      class:drop-target={v.id === "unfiled" && dragState.overFolder === "none"}
    >
      <Icon name={icons[v.id]} size={15} />
      <span class="label">{v.label}</span>
      <span class="count">{count(v.id) ?? ""}</span>
    </button>
  {/snippet}

  <section>
    {#each VIEWS.filter((v) => v.group === "main") as v (v.id)}
      {@render viewRow(v)}
    {/each}
  </section>

  <section>
    <div class="head"><span>Tidy up</span></div>
    {#each VIEWS.filter((v) => v.group === "tidy") as v (v.id)}
      {@render viewRow(v)}
    {/each}
    <button class="row" class:active={store.duplicatesOpen} onclick={() => (store.duplicatesOpen = true)} title="Memes that look like the same picture: keep one, the rest go to the trash">
      <Icon name="copy" size={15} />
      <span class="label">Duplicates</span>
      <span class="count">{store.duplicates.length || ""}</span>
    </button>
    {#each VIEWS.filter((v) => v.group === "trash") as v (v.id)}
      {@render viewRow(v)}
    {/each}
  </section>

  <section>
    <div class="head" class:drop-target={rootOver} data-drop-folder="root" title={dragState.active && dragState.kind === "folder" ? "Drop here to move the folder to the top level" : undefined}>
      <span>{rootOver ? "Top level" : "Folders"}</span>
      <span class="head-actions">
        {#if store.folders.some((f) => f.parent_id != null)}
          <button class="ghost icon" title={anyOpen ? "Collapse all" : "Expand all"} onclick={() => store.setAllFoldersOpen(!anyOpen)}>
            <Icon name={anyOpen ? "chevron" : "chevron-down"} size={13} />
          </button>
        {/if}
        <button class="ghost icon" title="New folder" onclick={() => newFolder(null)}><Icon name="plus" size={14} /></button>
      </span>
    </div>
    {#if store.folders.length > 8}
      <input class="tag-filter" type="text" placeholder="Find folder" bind:value={folderFilter} onkeydown={(e) => e.key === "Escape" && (folderFilter = "")} />
    {/if}
    {#if filteredFolders}
      {#each filteredFolders as f (f.id)}
        <FolderNode folder={f} children={new Map()} depth={0} oncontext={folderMenu} label={store.folderPath(f.id)} />
      {:else}
        <div class="empty faint">No folder matches</div>
      {/each}
    {:else}
      {#each children.get(null) ?? [] as f (f.id)}
        <FolderNode folder={f} {children} depth={0} oncontext={folderMenu} />
      {:else}
        <div class="empty faint">No folders yet. Click + to make one, then drag memes onto it.</div>
      {/each}
    {/if}
  </section>

  {#if store.saved.length}
    <section>
      <div class="head"><span>Smart folders</span></div>
      {#each store.saved as s (s.id)}
        <button
          class="row"
          class:active={store.effectiveQuery === s.query && store.folderId == null}
          title={s.query}
          onclick={() => runSaved(s.query)}
          oncontextmenu={(e) => savedMenu(e, s)}
        >
          <Icon name="bookmark" size={15} />
          <span class="label">{s.name}</span>
        </button>
      {/each}
    </section>
  {/if}

  <section class="tags">
    <div class="head"><span>Tags</span><span class="faint">{store.tags.length}</span></div>
    {#if store.tags.length > 12}
      <input class="tag-filter" type="text" placeholder="Filter tags" bind:value={tagFilter} />
    {/if}
    <div class="chips">
      {#each shownTags as t (t.id)}
        <button
          class="chip"
          class:active={store.query.includes(tagQuery(t.name))}
          onclick={() => store.setQuery(tagQuery(t.name))}
          oncontextmenu={(e) => tagMenu(e, t)}
        >
          {t.name}<span class="faint">{t.count}</span>
        </button>
      {:else}
        <div class="empty faint">Tags you add show up here</div>
      {/each}
    </div>
    {#if !tagFilter && store.tags.length > 40}
      <button class="ghost more" onclick={() => (showAllTags = !showAllTags)}>
        {showAllTags ? "Show fewer" : `Show all ${store.tags.length}`}
      </button>
    {/if}
  </section>
</aside>

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => (menu = null)} />
{/if}

<style>
  aside {
    background: var(--bg-1);
    border-right: 1px solid var(--line);
    overflow-y: auto;
    padding: 10px 8px 24px;
  }
  section {
    margin-bottom: 16px;
  }
  section + section {
    padding-top: 12px;
    border-top: 1px solid var(--line);
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 26px;
    padding: 0 4px 0 8px;
    margin-bottom: 2px;
    font: 600 10.5px/1 var(--mono);
    text-transform: uppercase;
    letter-spacing: 0.08em;
    color: var(--text-3);
    border: 1px dashed transparent;
    border-radius: var(--radius);
  }
  .head.drop-target {
    border-color: var(--accent-line);
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .head-actions {
    display: flex;
    gap: 0;
  }
  .head-actions button {
    padding: 4px 5px;
    color: var(--text-3);
  }
  .head-actions button:hover {
    color: var(--text);
  }
  .row {
    position: relative;
    width: 100%;
    height: 28px;
    background: transparent;
    border: 1px solid transparent;
    justify-content: flex-start;
    gap: 9px;
    padding: 0 8px;
    border-radius: var(--radius);
    color: var(--text-2);
  }
  .row :global(svg) {
    color: var(--text-3);
    transition: color 0.12s var(--ease);
  }
  .row:hover:not(:disabled) {
    background: var(--bg-2);
    border-color: transparent;
    color: var(--text);
  }
  .row.active {
    background: var(--accent-soft);
    color: var(--text);
  }
  .row.active::before {
    content: "";
    position: absolute;
    left: -8px;
    top: 6px;
    bottom: 6px;
    width: 2px;
    border-radius: 0 2px 2px 0;
    background: var(--accent);
  }
  .row.active :global(svg) {
    color: var(--accent);
  }
  .row.drop-target {
    border-color: var(--accent-line);
    background: var(--accent-soft);
  }
  .label {
    flex: 1;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    font: 11px var(--mono);
    color: var(--text-3);
  }
  .row.active .count {
    color: var(--text-2);
  }
  .empty {
    padding: 4px 10px;
    font-size: 12px;
    line-height: 1.5;
  }
  .tag-filter {
    width: calc(100% - 8px);
    margin: 2px 4px 8px;
    padding: 4px 8px;
    font-size: 12px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    padding: 0 4px;
  }
  .chip {
    height: 22px;
    padding: 0 7px;
    border-radius: var(--radius-sm);
    font-size: 12px;
    background: var(--bg-2);
    border-color: transparent;
    color: var(--text-2);
    gap: 6px;
  }
  .chip span {
    font: 10.5px var(--mono);
  }
  .chip:hover:not(:disabled) {
    color: var(--text);
    border-color: var(--line-strong);
  }
  .chip.active {
    background: var(--accent-soft);
    border-color: var(--accent-line);
    color: var(--accent-text);
  }
  .chip.active span {
    color: var(--accent-text);
    opacity: 0.7;
  }
  .more {
    margin: 8px 4px 0;
    padding: 3px 6px;
    font-size: 12px;
    color: var(--text-2);
  }
</style>
