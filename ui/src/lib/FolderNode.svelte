<script lang="ts">
  import Icon from "./Icon.svelte";
  import Self from "./FolderNode.svelte";
  import { store } from "./store.svelte";
  import { dragState, startFolderDrag, wasDragging } from "./drag.svelte";
  import type { Folder } from "./api";

  let {
    folder,
    children,
    depth,
    oncontext,
    label,
  }: {
    folder: Folder;
    children: Map<number | null, Folder[]>;
    depth: number;
    oncontext: (e: MouseEvent, f: Folder) => void;
    /** Text instead of the folder's name (the filtered list shows full paths). */
    label?: string;
  } = $props();

  let open = $derived(!!store.openFolders[folder.id]);
  let kids = $derived(children.get(folder.id) ?? []);
  let over = $derived(dragState.active && dragState.overFolder === String(folder.id));

  // Hovering a closed folder while dragging opens it, so you can reach subfolders.
  $effect(() => {
    if (!over || open || !kids.length) return;
    const t = setTimeout(() => store.setFolderOpen(folder.id, true), 700);
    return () => clearTimeout(t);
  });

  function toggle(e: MouseEvent) {
    e.stopPropagation();
    store.setFolderOpen(folder.id, !open);
  }
</script>

<button
  class="row"
  class:active={store.folderId === folder.id}
  class:drop-target={over}
  class:copy={over && dragState.copy}
  class:dragged={dragState.active && dragState.kind === "folder" && dragState.ids[0] === folder.id}
  style:padding-left="{6 + depth * 14}px"
  data-drop-folder={folder.id}
  title={store.folderPath(folder.id)}
  onclick={() => !wasDragging() && store.setFolder(folder.id)}
  onpointerdown={(e) => startFolderDrag(e, folder.id)}
  oncontextmenu={(e) => oncontext(e, folder)}
>
  {#if kids.length}
    <span class="caret" class:open role="presentation" onclick={toggle} onpointerdown={(e) => e.stopPropagation()}><Icon name="chevron" size={12} /></span>
  {:else}
    <span class="caret"></span>
  {/if}
  <Icon name="folder" size={15} />
  <span class="label">{label ?? folder.name}</span>
  <span class="count">{folder.count || ""}</span>
</button>
{#if open}
  {#each kids as k (k.id)}
    <Self folder={k} {children} depth={depth + 1} {oncontext} />
  {/each}
{/if}

<style>
  .row {
    width: 100%;
    background: transparent;
    border: 1px solid transparent;
    justify-content: flex-start;
    padding: 5px 8px;
    border-radius: 7px;
    color: var(--text-2);
    gap: 5px;
  }
  .row:hover {
    background: var(--bg-2);
    color: var(--text);
  }
  .row.active {
    background: var(--accent-soft);
    color: var(--text);
  }
  .row.drop-target {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .row.drop-target.copy {
    border-style: dashed;
  }
  .row.dragged {
    opacity: 0.45;
  }
  .caret {
    width: 14px;
    display: inline-grid;
    place-items: center;
    color: var(--text-3);
    transition: transform 0.12s;
  }
  .caret.open {
    transform: rotate(90deg);
  }
  .label {
    flex: 1;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    color: var(--text-3);
    font-size: 11px;
  }
</style>
