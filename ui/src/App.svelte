<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, type ImportProgress } from "./lib/api";
  import { store, actions, toast } from "./lib/store.svelte";
  import Sidebar from "./lib/Sidebar.svelte";
  import TopBar from "./lib/TopBar.svelte";
  import Grid from "./lib/Grid.svelte";
  import Detail from "./lib/Detail.svelte";
  import StatusBar from "./lib/StatusBar.svelte";
  import Viewer from "./lib/Viewer.svelte";
  import Dialog from "./lib/Dialog.svelte";
  import Toasts from "./lib/Toasts.svelte";
  import JobsPanel from "./lib/JobsPanel.svelte";
  import TextMemeDialog from "./lib/TextMemeDialog.svelte";
  import DiscordPanel from "./lib/DiscordPanel.svelte";
  import FolderPicker from "./lib/FolderPicker.svelte";
  import LocationBar from "./lib/LocationBar.svelte";

  let dropping = $state(false);
  let textDialogOpen = $state(false);

  let refreshTimer: ReturnType<typeof setTimeout> | undefined;
  function scheduleRefresh(ms = 400) {
    clearTimeout(refreshTimer);
    refreshTimer = setTimeout(() => store.refreshAll(), ms);
  }

  async function importPaths(paths: string[]) {
    if (!paths.length) return;
    try {
      await api.importPaths(paths, store.folderId);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  export async function pickFiles(directory: boolean) {
    const sel = await open({
      multiple: true,
      directory,
      title: directory ? "Import folders (subfolders become library folders)" : "Import memes",
      filters: directory
        ? undefined
        : [{ name: "Memes", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", "mp4", "webm", "mov", "mkv", "m4v", "txt"] }],
    });
    if (!sel) return;
    await importPaths(Array.isArray(sel) ? sel : [sel]);
  }

  onMount(() => {
    store.refreshAll();
    store.refreshDiscord();
    api.importStatus().then((p) => (store.importProgress = p.running ? p : null));

    const unlisten: Promise<() => void>[] = [
      listen<ImportProgress>("import-progress", (e) => {
        store.importProgress = e.payload;
        if (!e.payload.running) {
          const p = e.payload;
          const parts = [`${p.added} added`];
          if (p.duplicates) parts.push(`${p.duplicates} already in library`);
          if (p.skipped) parts.push(`${p.skipped} skipped`);
          toast(`Import finished: ${parts.join(", ")}`, p.errors.length ? "error" : "success", 5000);
          scheduleRefresh(50);
        }
      }),
      listen("library-changed", () => scheduleRefresh()),
      listen<import("./lib/api").SyncStatus>("discord-status", (e) => {
        if (store.discord) store.discord.sync = e.payload;
        if (!e.payload.running) store.refreshDiscord();
      }),
      listen<{ id: number; thumb_path: string | null }>("item-updated", (e) => {
        store.patchItem(e.payload.id, { thumb_path: e.payload.thumb_path });
        if (e.payload.id === store.focusId) store.detailVersion++;
      }),
      getCurrentWebview().onDragDropEvent((e) => {
        if (e.payload.type === "enter" || e.payload.type === "over") dropping = true;
        else if (e.payload.type === "leave") dropping = false;
        else if (e.payload.type === "drop") {
          dropping = false;
          importPaths(e.payload.paths);
        }
      }),
    ];

    // Keep job counters fresh while there's background work.
    const poll = setInterval(() => {
      const busy = store.jobStats.some((s) => s.queued + s.running > 0) || store.importProgress?.running;
      if (busy) {
        store.refreshJobs();
        api.libraryInfo().then((i) => (store.info = i));
      }
    }, 1500);

    return () => {
      clearInterval(poll);
      unlisten.forEach((p) => p.then((f) => f()));
    };
  });

  function isTyping(e: KeyboardEvent) {
    const t = e.target as HTMLElement | null;
    return !!t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable);
  }

  function onKey(e: KeyboardEvent) {
    const ctrl = e.ctrlKey || e.metaKey;
    if (ctrl && e.key.toLowerCase() === "f") {
      e.preventDefault();
      document.getElementById("search")?.focus();
      return;
    }
    if (isTyping(e)) {
      if (e.key === "Escape") (e.target as HTMLElement).blur();
      return;
    }
    if (store.viewerId != null || store.picker) return; // they handle their own keys

    const ids = store.targetIds();
    const first = ids[0];
    if (e.key === "/") {
      e.preventDefault();
      document.getElementById("search")?.focus();
    } else if (ctrl && e.key.toLowerCase() === "a") {
      e.preventDefault();
      store.selectAll();
    } else if (ctrl && e.shiftKey && e.key.toLowerCase() === "c" && first != null) {
      e.preventDefault();
      actions.copyImage(first);
    } else if (ctrl && e.key.toLowerCase() === "c" && ids.length) {
      e.preventDefault();
      actions.copyFiles(ids);
    } else if (e.key.toLowerCase() === "l" && !ctrl && ids.length) {
      actions.copyDiscordLinks(ids);
    } else if (e.key === "Delete" && ids.length) {
      actions.remove(ids);
    } else if (e.key.toLowerCase() === "f" && !ctrl && ids.length) {
      actions.toggleFavorite(ids);
    } else if (e.key.toLowerCase() === "t" && !ctrl && ids.length) {
      e.preventDefault();
      actions.addTags(ids);
    } else if (e.key.toLowerCase() === "m" && !ctrl && ids.length) {
      e.preventDefault();
      actions.openPicker("move", ids);
    } else if (e.key.toLowerCase() === "a" && !ctrl && ids.length) {
      e.preventDefault();
      actions.openPicker("add", ids);
    } else if (e.key === " " && (ctrl || store.picking) && store.focusId != null) {
      // Tick / untick the focused meme (after moving with Ctrl+arrows, or arrows in select mode).
      e.preventDefault();
      store.select(store.focusId, "toggle");
    } else if ((e.key === "Enter" || e.key === " ") && first != null) {
      e.preventDefault();
      store.viewerId = store.picking && store.focusId != null ? store.focusId : first;
    } else if (e.key === "Escape") {
      store.clearSelection();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="app">
  <TopBar onImport={pickFiles} onNewText={() => (textDialogOpen = true)} />
  <div class="body">
    <Sidebar />
    <main>
      <LocationBar />
      <div class="gridwrap"><Grid onImport={pickFiles} /></div>
    </main>
    <Detail />
  </div>
  <StatusBar />
</div>

{#if dropping}
  <div class="drop">
    <div class="drop-card">
      <div class="drop-title">Drop to import</div>
      <div class="muted">
        Files and folders go into {store.folderId == null
          ? "the library"
          : `“${store.folderPath(store.folderId)}”`}. Subfolders become folders.
      </div>
    </div>
  </div>
{/if}

{#if store.viewerId != null}
  <Viewer />
{/if}
{#if store.showJobs}
  <JobsPanel />
{/if}
{#if store.showDiscord}
  <DiscordPanel />
{/if}
{#if textDialogOpen}
  <TextMemeDialog onClose={() => (textDialogOpen = false)} />
{/if}
{#if store.picker}
  <FolderPicker />
{/if}
<Dialog />
<Toasts />

<style>
  .app {
    display: grid;
    grid-template-rows: auto 1fr auto;
    height: 100%;
  }
  .body {
    display: grid;
    grid-template-columns: 240px 1fr auto;
    min-height: 0;
  }
  main {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .gridwrap {
    flex: 1;
    min-height: 0;
    position: relative;
  }
  .drop {
    position: fixed;
    inset: 0;
    background: rgba(17, 18, 20, 0.82);
    display: grid;
    place-items: center;
    z-index: 50;
    pointer-events: none;
  }
  .drop-card {
    border: 2px dashed var(--accent);
    border-radius: 10px;
    padding: 48px 64px;
    text-align: center;
    background: var(--bg-1);
  }
  .drop-title {
    font-size: 22px;
    font-weight: 700;
    margin-bottom: 6px;
  }
</style>
