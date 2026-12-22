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
    pinned: "pin",
    templates: "layout",
    untagged: "tag",
    unfiled: "inbox",
    local: "upload",
    trash: "trash",
  };

  // "Not on Discord" only means something once there is a vault to upload to.
  let hasVault = $derived(!!store.discord?.settings.vault_channel_id);

  function count(v: View): number | undefined {
    const s = store.info?.stats;
    if (!s) return undefined;
    return { all: s.items, recent: undefined, fav: s.favorites || undefined, pinned: s.pinned || undefined, templates: s.templates || undefined, untagged: s.untagged, unfiled: s.unfiled || undefined, local: s.not_on_discord || undefined, trash: s.trashed || undefined }[v];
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

  // Sections you folded away, and whether "Tidy up" is unfolded.
  type Section = "folders" | "smart" | "tags" | "tidy";
  let fold = $state<Record<string, boolean>>({ tidy: true, ...JSON.parse(localStorage.getItem("sidebarFolded") ?? "{}") });
  function toggleFold(k: Section) {
    fold[k] = !fold[k];
    localStorage.setItem("sidebarFolded", JSON.stringify(fold));
  }
  // It also opens while one of its views is shown, or while memes are dragged (to "No folder").
  let tidyOpen = $derived(
    !fold.tidy ||
      (store.folderId == null && VIEWS.some((v) => v.group === "tidy" && v.id === store.view)) ||
      (dragState.active && dragState.kind === "items"),
  );

  let findFolder = $state(false);
  let folderFilter = $state("");
  function toggleFind() {
    findFolder = !findFolder;
    folderFilter = "";
    if (findFolder) {
      fold.folders = false;
      requestAnimationFrame(() => document.getElementById("find-folder")?.focus());
    }
  }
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

  const TAGS = 14;
  let tagFilter = $state("");
  let showAllTags = $state(false);
  let shownTags = $derived.by(() => {
    const f = tagFilter.trim().toLowerCase();
    const list = f ? store.tags.filter((t) => t.name.includes(f)) : store.tags;
    return showAllTags ? list.slice(0, 500) : list.slice(0, TAGS);
  });

  function toggleTag(name: string) {
    const q = tagQuery(name);
    store.setQuery(store.query === q ? "" : q);
  }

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

  let savedActive = $derived(store.folderId == null && !!store.query && store.saved.some((x) => x.query === store.effectiveQuery));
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
    store.kind = null;
    store.setQuery(q);
  }
</script>

<aside>
  {#snippet viewRow(v: (typeof VIEWS)[number])}
    <button
      class="row"
      class:active={store.view === v.id && store.folderId == null && !(v.id === "all" && savedActive)}
      onclick={() => store.setView(v.id)}
      data-drop-folder={v.id === "unfiled" ? "none" : undefined}
      class:drop-target={v.id === "unfiled" && dragState.overFolder === "none"}
    >
      <Icon name={icons[v.id]} size={16} />
      <span class="label">{v.label}</span>
      <span class="count">{count(v.id) ?? ""}</span>
    </button>
  {/snippet}

  {#snippet title(key: Section, text: string)}
    <button class="title" aria-expanded={!fold[key]} onclick={() => toggleFold(key)}>
      {text}<span class="tw" class:open={!fold[key]}><Icon name="chevron" size={12} /></span>
    </button>
  {/snippet}

  <div class="scroll">
    <section>
      {#each VIEWS.filter((v) => v.group === "main" && (v.id !== "pinned" || store.info?.stats.pinned || store.view === "pinned") && (v.id !== "templates" || store.info?.stats.templates || store.view === "templates")) as v (v.id)}
        {@render viewRow(v)}
      {/each}
    </section>

    <section>
      <div class="head" class:drop-target={rootOver} data-drop-folder="root" title={dragState.active && dragState.kind === "folder" ? "Drop here to move the folder to the top level" : undefined}>
        {#if rootOver}<span class="title">Top level</span>{:else}{@render title("folders", "Folders")}{/if}
        <span class="head-actions">
          <span class="quiet" class:show={findFolder}>
            {#if store.folders.length > 8}
              <button class="ghost icon" class:on={findFolder} title="Find a folder" aria-label="Find a folder" onclick={toggleFind}><Icon name="search" size={13} /></button>
            {/if}
            {#if store.folders.some((f) => f.parent_id != null)}
              <button class="ghost icon" title={anyOpen ? "Collapse all" : "Expand all"} aria-label={anyOpen ? "Collapse all" : "Expand all"} onclick={() => store.setAllFoldersOpen(!anyOpen)}>
                <Icon name={anyOpen ? "chevron" : "chevron-down"} size={13} />
              </button>
            {/if}
          </span>
          <button class="ghost icon" title="New folder" aria-label="New folder" onclick={() => newFolder(null)}><Icon name="plus" size={14} /></button>
        </span>
      </div>
      {#if !fold.folders}
        {#if findFolder}
          <input id="find-folder" class="filter" type="text" placeholder="Find a folder" bind:value={folderFilter} onkeydown={(e) => e.key === "Escape" && toggleFind()} />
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
      {/if}
    </section>

    {#if store.saved.length}
      <section>
        <div class="head">{@render title("smart", "Smart folders")}</div>
        {#if !fold.smart}
          {#each store.saved as s (s.id)}
            <button
              class="row"
              class:active={store.effectiveQuery === s.query && store.folderId == null}
              title={s.query}
              onclick={() => runSaved(s.query)}
              oncontextmenu={(e) => savedMenu(e, s)}
            >
              <Icon name="bookmark" size={16} />
              <span class="label">{s.name}</span>
            </button>
          {/each}
        {/if}
      </section>
    {/if}

    <section>
      <div class="head">{@render title("tags", "Tags")}</div>
      {#if !fold.tags}
        {#if showAllTags && store.tags.length > TAGS}
          <input class="filter" type="text" placeholder="Find a tag" bind:value={tagFilter} />
        {/if}
        <div class="chips">
          {#each shownTags as t (t.id)}
            <button
              class="chip"
              class:active={store.query.includes(tagQuery(t.name))}
              title="{t.count.toLocaleString()} {t.count === 1 ? 'meme' : 'memes'}"
              onclick={() => toggleTag(t.name)}
              oncontextmenu={(e) => tagMenu(e, t)}
            >{t.name}</button>
          {:else}
            <div class="empty faint">{tagFilter ? "No tag matches" : "Tags you add show up here"}</div>
          {/each}
          {#if store.tags.length > TAGS}
            <button class="chip more" onclick={() => { showAllTags = !showAllTags; tagFilter = ""; }}>
              {showAllTags ? "Show fewer" : `+${store.tags.length - TAGS} more`}
            </button>
          {/if}
        </div>
      {/if}
    </section>
  </div>

  <div class="foot">
    <button class="row" aria-expanded={tidyOpen} onclick={() => toggleFold("tidy")}>
      <Icon name="sparkles" size={16} />
      <span class="label">Tidy up</span>
      <span class="tw" class:open={tidyOpen}><Icon name="chevron" size={12} /></span>
    </button>
    {#if tidyOpen}
      <div class="sub">
        {#each VIEWS.filter((v) => v.group === "tidy" && (v.id !== "local" || hasVault || store.view === "local")) as v (v.id)}
          {@render viewRow(v)}
        {/each}
        <button class="row" class:active={store.duplicatesOpen} onclick={() => (store.duplicatesOpen = true)} title="Memes that look like the same picture: keep one, the rest go to the trash">
          <Icon name="copy" size={16} />
          <span class="label">Duplicates</span>
          <span class="count">{store.duplicates.length || ""}</span>
        </button>
      </div>
    {/if}
    {#each VIEWS.filter((v) => v.group === "trash") as v (v.id)}
      {@render viewRow(v)}
    {/each}
  </div>
</aside>

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => (menu = null)} />
{/if}

<style>
  aside {
    background: var(--bg-1);
    border-right: 1px solid var(--line);
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 12px 8px 12px;
  }
  .foot {
    flex: none;
    padding: 6px 8px;
    border-top: 1px solid var(--line);
  }
  .sub {
    padding-left: 14px;
  }
  section + section {
    margin-top: 18px;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 28px;
    padding-right: 2px;
    margin-bottom: 2px;
    border: 1px dashed transparent;
    border-radius: var(--radius);
  }
  .title {
    padding: 0 8px;
    height: 24px;
    background: none;
    border: none;
    gap: 4px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-3);
  }
  .title:hover:not(:disabled) {
    background: none;
    color: var(--text-2);
  }
  .tw {
    display: inline-grid;
    color: var(--text-3);
    transition: transform 0.14s var(--ease);
  }
  .tw.open {
    transform: rotate(90deg);
  }
  .title .tw {
    opacity: 0;
  }
  .title:hover .tw,
  .title:focus-visible .tw,
  .title .tw:not(.open) {
    opacity: 1;
  }
  .head.drop-target {
    border-color: var(--accent-line);
    background: var(--accent-soft);
  }
  .head.drop-target .title {
    color: var(--accent-text);
  }
  .head-actions,
  .quiet {
    display: flex;
  }
  /* Only the + stays; the rest shows when you're here. */
  .quiet {
    opacity: 0;
    transition: opacity 0.12s var(--ease);
  }
  section:hover .quiet,
  .head:focus-within .quiet,
  .quiet.show {
    opacity: 1;
  }
  .head-actions button {
    padding: 5px;
    color: var(--text-3);
  }
  .head-actions button:hover,
  .head-actions button.on {
    color: var(--text);
  }
  .row {
    width: 100%;
    height: 30px;
    background: transparent;
    border: 1px solid transparent;
    justify-content: flex-start;
    gap: 10px;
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
  .row.active > :global(svg) {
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
  .empty {
    padding: 4px 8px;
    font-size: 12px;
    line-height: 1.5;
  }
  .filter {
    width: calc(100% - 8px);
    margin: 2px 4px 8px;
    padding: 4px 8px;
    font-size: 12px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    padding: 2px 8px 0;
  }
  .chip {
    height: 24px;
    padding: 0 9px;
    border-radius: 12px;
    font-size: 12px;
    background: var(--bg-2);
    border-color: transparent;
    color: var(--text-2);
  }
  .chip:hover:not(:disabled) {
    color: var(--text);
    border-color: transparent;
  }
  .chip.active {
    background: var(--accent-soft);
    border-color: var(--accent-line);
    color: var(--accent-text);
  }
  .chip.more {
    background: none;
    color: var(--text-3);
  }
</style>
