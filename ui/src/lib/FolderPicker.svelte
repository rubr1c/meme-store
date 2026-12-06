<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount, tick } from "svelte";
  import { store, actions, toast } from "./store.svelte";
  import { api, type Folder } from "./api";

  const p = store.picker!;
  const n = p.ids.length;
  const memes = n === 1 ? "1 meme" : `${n} memes`;
  const movingFolder = p.mode === "folder" ? store.folderById.get(p.ids[0]) : undefined;
  // Fixed while the picker is open, so ticking a folder doesn't shift rows under the pointer.
  const recentAtOpen = [...store.recentFolders];

  let query = $state("");
  let active = $state(0);
  let input: HTMLInputElement | undefined = $state();
  let listEl: HTMLDivElement | undefined = $state();
  /** add mode: how many of the memes each folder holds. */
  let counts = $state(new Map<number, number>());
  let before: [number, number][] = [];
  let changed = $state(false);

  onMount(async () => {
    input?.focus();
    if (p.mode === "add") {
      before = await api.itemMemberships(p.ids);
      counts = new Map(await api.folderCountsFor(p.ids));
    }
  });

  // Folders in tree order with depth, so the list reads like the sidebar.
  let ordered = $derived.by(() => {
    const kids = new Map<number | null, Folder[]>();
    for (const f of store.folders) {
      const k = f.parent_id ?? null;
      kids.set(k, [...(kids.get(k) ?? []), f]);
    }
    const out: { f: Folder; depth: number }[] = [];
    const skip = new Set<number>();
    const walk = (parent: number | null, depth: number) => {
      for (const f of (kids.get(parent) ?? []).sort((a, b) => a.name.localeCompare(b.name))) {
        // Moving a folder: it can't go inside itself.
        if (movingFolder && (f.id === movingFolder.id || skip.has(f.parent_id ?? -1))) {
          skip.add(f.id);
          continue;
        }
        out.push({ f, depth });
        walk(f.id, depth + 1);
      }
    };
    walk(null, 0);
    return out;
  });

  type Row =
    | { kind: "folder"; f: Folder; depth: number; recent?: boolean }
    | { kind: "none" }
    | { kind: "create"; name: string };

  let rows = $derived.by((): Row[] => {
    const q = query.trim().toLowerCase();
    const out: Row[] = [];
    if (!q) {
      if (p.mode !== "add") out.push({ kind: "none" });
      const recent = recentAtOpen
        .map((id) => ordered.find((o) => o.f.id === id))
        .filter((o): o is { f: Folder; depth: number } => !!o)
        .slice(0, 4);
      for (const o of recent) out.push({ kind: "folder", f: o.f, depth: 0, recent: true });
      for (const o of ordered) out.push({ kind: "folder", ...o });
    } else {
      const words = q.split(/\s+/);
      for (const o of ordered) {
        const path = store.folderPath(o.f.id).toLowerCase();
        if (words.every((w) => path.includes(w))) out.push({ kind: "folder", f: o.f, depth: 0 });
      }
      if (!store.folders.some((f) => f.name.toLowerCase() === q)) out.push({ kind: "create", name: query.trim() });
    }
    return out;
  });

  $effect(() => {
    void query;
    active = 0;
  });

  function title() {
    if (p.mode === "add") return `Folders for ${memes}`;
    if (p.mode === "move") return store.folderId == null ? `Move ${memes} to…` : `Move ${memes} out of ${store.folderPath(store.folderId)} to…`;
    return `Move folder “${movingFolder?.name}” into…`;
  }

  function close() {
    store.picker = null;
    if (p.mode === "add" && changed) {
      toast(`Updated folders for ${memes}`, "success", 6000, {
        label: "Undo",
        run: async () => {
          await api.setMemberships(p.ids, before);
          toast("Undone");
          await store.refreshAll();
        },
      });
      store.refreshAll();
    }
  }

  async function choose(row: Row) {
    if (row.kind === "create") {
      try {
        const id = await api.createFolder(row.name, null);
        await store.refreshSidebar();
        query = "";
        return choose({ kind: "folder", f: store.folderById.get(id)!, depth: 0 });
      } catch (e) {
        return toast(String(e), "error");
      }
    }
    if (p.mode === "add") {
      if (row.kind !== "folder") return;
      const id = row.f.id;
      const has = counts.get(id) ?? 0;
      if (has === n) {
        await api.removeFromFolders(p.ids, [id]);
        counts.set(id, 0);
      } else {
        await api.addToFolders(p.ids, [id]);
        counts.set(id, n);
        store.touchRecent(id);
      }
      counts = new Map(counts);
      changed = true;
      return;
    }
    store.picker = null;
    if (p.mode === "move") {
      await actions.moveTo(p.ids, row.kind === "folder" ? row.f.id : null);
    } else if (movingFolder) {
      const target = row.kind === "folder" ? row.f.id : null;
      try {
        await api.moveFolder(movingFolder.id, target);
        toast(`Moved “${movingFolder.name}” into ${target == null ? "the top level" : store.folderPath(target)}`, "success");
        await store.refreshSidebar();
      } catch (e) {
        toast(String(e), "error");
      }
    }
  }

  async function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(0, Math.min(rows.length - 1, active + (e.key === "ArrowDown" ? 1 : -1)));
      await tick();
      listEl?.querySelector(".row.active")?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter") {
      e.preventDefault();
      const row = rows[active];
      if (row) await choose(row);
    }
  }

  function boxState(id: number): "all" | "some" | "none" {
    const c = counts.get(id) ?? 0;
    return c === 0 ? "none" : c >= n ? "all" : "some";
  }
</script>

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && close()}>
  <div class="panel" role="dialog" aria-label={title()}>
    <div class="head">
      <h3>{title()}</h3>
      <button class="ghost icon" title="Close (Esc)" onclick={close}><Icon name="x" /></button>
    </div>
    <div class="search">
      <Icon name="search" size={14} />
      <input bind:this={input} bind:value={query} placeholder="Find or create a folder…" onkeydown={onKey} spellcheck="false" />
    </div>
    <div class="list" bind:this={listEl}>
      {#each rows as row, i (row.kind === "folder" ? `${row.recent ? "r" : "f"}${row.f.id}` : row.kind)}
        {#if row.kind === "folder" && i > 0 && rows[i - 1].kind === "folder" && (rows[i - 1] as { recent?: boolean }).recent && !row.recent}
          <div class="sep">All folders</div>
        {:else if row.kind === "folder" && row.recent && (i === 0 || rows[i - 1].kind !== "folder")}
          <div class="sep">Recent</div>
        {/if}
        <button
          class="row"
          class:active={i === active}
          onpointerenter={() => (active = i)}
          onclick={() => choose(row)}
        >
          {#if row.kind === "none"}
            <Icon name={p.mode === "folder" ? "folder" : "inbox"} size={15} />
            <span class="name">{p.mode === "folder" ? "Top level" : store.folderId == null ? "No folder (unfiled)" : `Just take out of ${store.folderPath(store.folderId)}`}</span>
          {:else if row.kind === "create"}
            <Icon name="folder-plus" size={15} />
            <span class="name">Create folder “{row.name}”</span>
          {:else}
            {#if p.mode === "add"}
              {@const s = boxState(row.f.id)}
              <span class="box" class:on={s === "all"} class:some={s === "some"}>{s === "all" ? "✓" : s === "some" ? "–" : ""}</span>
            {/if}
            <span class="indent" style:width="{row.depth * 14}px"></span>
            <Icon name="folder" size={15} />
            {#if query.trim() || row.recent}
              <span class="name">{store.folderPath(row.f.id)}</span>
            {:else}
              <span class="name">{row.f.name}</span>
            {/if}
            <span class="count">{row.f.count || ""}</span>
            {#if p.mode !== "add" && row.f.id === store.folderId}<span class="faint small">current</span>{/if}
          {/if}
        </button>
      {:else}
        <div class="faint empty">No folders yet. Type a name to create one.</div>
      {/each}
    </div>
    <div class="foot">
      <span class="faint small">
        {#if p.mode === "add"}
          One copy of the file, any number of folders. ↑↓ and Enter to tick.
        {:else}
          ↑↓ to pick, Enter to {p.mode === "move" ? "move" : "choose"}.
        {/if}
      </span>
      {#if p.mode === "add"}<button class="primary" onclick={close}>Done</button>{/if}
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(8, 9, 10, 0.6);
    display: grid;
    place-items: start center;
    padding-top: 12vh;
    z-index: 130;
  }
  .panel {
    width: 520px;
    max-height: 70vh;
    display: flex;
    flex-direction: column;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 10px;
    box-shadow: 0 20px 60px rgba(8, 9, 10, 0.62);
    overflow: hidden;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 14px 6px 16px;
  }
  h3 {
    margin: 0;
    font-size: 15px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 4px 12px 8px;
    padding: 0 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg-2);
    color: var(--text-3);
  }
  .search:focus-within {
    border-color: var(--accent-line);
  }
  .search input {
    flex: 1;
    border: none;
    background: transparent;
    box-shadow: none;
    padding: 8px 2px;
  }
  .list {
    overflow-y: auto;
    padding: 0 8px 8px;
    flex: 1;
  }
  .sep {
    font: 600 10.5px/1 var(--mono);
    text-transform: uppercase;
    letter-spacing: 0.08em;
    color: var(--text-3);
    padding: 8px 8px 4px;
  }
  .row {
    width: 100%;
    background: transparent;
    border: 1px solid transparent;
    justify-content: flex-start;
    gap: 8px;
    padding: 6px 8px;
    border-radius: var(--radius);
    color: var(--text-2);
  }
  .row.active {
    background: var(--bg-3);
    color: var(--text);
  }
  .indent {
    flex: none;
  }
  .name {
    flex: 1;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    color: var(--text-3);
    font: 11px var(--mono);
  }
  .box {
    width: 16px;
    height: 16px;
    flex: none;
    border-radius: 4px;
    border: 1.5px solid var(--text-3);
    display: grid;
    place-items: center;
    font-size: 11px;
    font-weight: 700;
    color: var(--accent-fg);
  }
  .box.on,
  .box.some {
    background: var(--accent);
    border-color: var(--accent);
  }
  .foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 10px 14px;
    border-top: 1px solid var(--line);
  }
  .small {
    font-size: 12px;
  }
  .empty {
    padding: 14px;
    text-align: center;
  }
</style>
