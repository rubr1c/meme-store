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
  import LinkDialog from "./lib/LinkDialog.svelte";
  import Toasts from "./lib/Toasts.svelte";
  import JobsPanel from "./lib/JobsPanel.svelte";
  import TextMemeDialog from "./lib/TextMemeDialog.svelte";
  import DuplicatesDialog from "./lib/DuplicatesDialog.svelte";
  import DiscordPanel from "./lib/DiscordPanel.svelte";
  import FolderPicker from "./lib/FolderPicker.svelte";
  import LocationBar from "./lib/LocationBar.svelte";
  import TagDialog from "./lib/TagDialog.svelte";
  import TagMode from "./lib/TagMode.svelte";
  import VideoEditor from "./lib/VideoEditor.svelte";
  import MemeMaker from "./lib/MemeMaker.svelte";
  import PictureEditor from "./lib/PictureEditor.svelte";
  import TemplatePick from "./lib/TemplatePick.svelte";
  import SettingsDialog from "./lib/SettingsDialog.svelte";
  import ShortcutsDialog from "./lib/ShortcutsDialog.svelte";

  let dropping = $state(false);
  let textDialogOpen = $state(false);
  let textDialogBody = $state("");

  let uploadTimer: ReturnType<typeof setTimeout> | undefined;
  // Background changes (imports, downloads) come in bursts: look at most every 1.5 s, and once
  // more after the burst, so the grid neither flickers nor waits for the import to finish.
  let bgTimer: ReturnType<typeof setTimeout> | undefined;
  let bgLast = 0;
  function scheduleRefresh(ms = 400) {
    if (bgTimer) return;
    const wait = Math.max(ms, bgLast + 1500 - Date.now());
    bgTimer = setTimeout(() => {
      bgTimer = undefined;
      bgLast = Date.now();
      store.backgroundRefresh();
    }, wait);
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
        : [{ name: "Memes", extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", "mp4", "webm", "mov", "mkv", "m4v", "mp3", "m4a", "ogg", "opus", "wav", "flac", "aac", "txt"] }],
    });
    if (!sel) return;
    await importPaths(Array.isArray(sel) ? sel : [sel]);
  }

  /** `x.com/someone/status/15778…` for messages. */
  function shortLink(url: string) {
    const s = url.replace(/^https?:\/\/(www\.)?/, "");
    return s.length > 42 ? s.slice(0, 41) + "…" : s;
  }

  function linksQueued(n: number) {
    toast(n ? `Downloading ${n === 1 ? "the link" : `${n} links`}…` : "Already downloading that link", "info");
    store.refreshJobs();
  }

  let linkDialogOpen = $state(false);

  async function addFromLink(r: { text: string; clip: { start_ms: number | null; end_ms: number | null } | null } | null) {
    linkDialogOpen = false;
    if (!r?.text.trim()) return;
    try {
      linksQueued(await api.importLinks(r.text, store.folderId, [], r.clip));
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** Ctrl+V: copied files, links, a copied picture, or text for a text meme. */
  async function pasteImport() {
    try {
      const r = await api.pasteImport(store.folderId);
      if (r.kind === "links") linksQueued(r.count);
      else if (r.kind === "image") {
        toast(r.added ? "Pasted picture added" : "That picture is already in your library", r.added ? "success" : "info");
        await store.refreshAll();
        store.select(r.id);
      } else if (r.kind === "text") {
        textDialogBody = r.text;
        textDialogOpen = true;
      } else if (r.kind === "nothing") toast("Nothing to paste: copy a picture, video, file or link first");
      // "files": the import shows its own progress.
    } catch (e) {
      toast(String(e), "error");
    }
  }

  store.resumePlace();
  // An open editor holds unsaved work: tell the app, so the window isn't freed while hidden.
  $effect(() => {
    api.mainBusy(store.editId != null || store.textId != null || store.pictureIds != null || store.tagMode).catch(() => {});
  });
  $effect(() => {
    void [store.view, store.folderId, store.kind, store.sort, store.query];
    store.keepPlace();
  });

  onMount(() => {
    store.refreshAll();
    api.discordCopyLimit().then((mb) => (store.discordMb = mb), () => {});
    store.refreshDiscord();
    api.importStatus().then((p) => (store.importProgress = p.running ? p : null));
    api.visionStatus().then((v) => (store.vision = v), () => {});

    const unlisten: Promise<() => void>[] = [
      listen<import("./lib/api").VisionStatus>("vision-changed", (e) => {
        store.vision = e.payload;
      }),
      listen<ImportProgress>("import-progress", (e) => {
        store.importProgress = e.payload;
        if (!e.payload.running) {
          const p = e.payload;
          const parts = [`${p.added} added`];
          if (p.duplicates) parts.push(`${p.duplicates} already in library`);
          if (p.skipped) parts.push(`${p.skipped} skipped`);
          toast(`Import finished: ${parts.join(", ")}`, p.errors.length ? "error" : "success", 5000);
          store.backgroundRefresh(true);
        }
      }),
      listen<{ reset?: boolean } | null>("library-changed", (e) => {
        // A restored backup replaces everything: reload at once.
        if (e.payload?.reset) store.refreshAll();
        else scheduleRefresh();
      }),
      listen<{ added: number; folder: string }>("watch-imported", (e) => {
        const { added, folder } = e.payload;
        toast(`${added === 1 ? "1 new meme" : `${added} new memes`} from ${folder}`, "success", 4000);
        store.backgroundRefresh(true);
      }),
      listen<{ id: number; name: string; sent: number; total: number; active: boolean; shrinking?: boolean }>("upload-progress", (e) => {
        const p = e.payload;
        clearTimeout(uploadTimer);
        if (!p.active) return void (store.upload = null);
        // Making the smaller copy sends one notice and can take minutes: it stays until the next one.
        if (p.shrinking) return void (store.upload = { id: p.id, name: p.name, sent: 0, total: 0, rate: 0, at: performance.now(), shrinking: true });
        // Updates come every 0.4 s while an upload runs; if they stop, so does the bar.
        uploadTimer = setTimeout(() => (store.upload = null), 4000);
        const now = performance.now();
        const prev = store.upload?.id === p.id && p.sent >= store.upload.sent ? store.upload : null;
        // Smoothed speed, so the time left doesn't jump around.
        const inst = prev && now > prev.at ? ((p.sent - prev.sent) * 1000) / (now - prev.at) : 0;
        const rate = prev ? (prev.rate ? prev.rate * 0.8 + inst * 0.2 : inst) : 0;
        store.upload = { id: p.id, name: p.name, sent: p.sent, total: p.total, rate, at: now };
      }),
      listen<{ url: string; ids: number[]; added: number }>("link-imported", (e) => {
        const { url, ids, added } = e.payload;
        const text = added
          ? `${added > 1 ? `${added} memes` : "Meme"} downloaded from ${shortLink(url)}`
          : `Already in your library: ${shortLink(url)}`;
        const show = ids.length ? { label: "Show", run: () => (store.viewerId = ids[0]) } : undefined;
        toast(text, added ? "success" : "info", 4000, show);
        // You asked for it: show it now, not behind a "new memes" button.
        if (added) store.backgroundRefresh(true);
        else scheduleRefresh(50);
      }),
      listen<{ url: string; error: string }>("link-failed", (e) => {
        toast(`Couldn't download ${shortLink(e.payload.url)}: ${e.payload.error}`, "error", 9000);
        store.refreshJobs();
      }),
      listen<import("./lib/api").SyncStatus>("discord-status", (e) => {
        if (store.discord) store.discord.sync = e.payload;
        if (!e.payload.running) store.refreshDiscord();
      }),
      listen<import("./lib/api").CommandsStatus>("discord-commands", (e) => {
        if (store.discord) store.discord.commands = { ...store.discord.commands, ...e.payload };
      }),
      listen<{ id: number; summary: import("./lib/api").ItemSummary | null }>("item-updated", (e) => {
        if (e.payload.summary) store.patchItem(e.payload.id, e.payload.summary);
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
    // Dialogs handle their own keys.
    if (store.viewerId != null || store.editId != null || store.textId != null || store.pictureIds != null || store.showTemplates || store.picker || store.duplicatesOpen || store.tagIds || store.tagMode || store.showSettings || store.showShortcuts) return;
    if (e.key === "?" || (e.key === "/" && e.shiftKey)) {
      e.preventDefault();
      store.showShortcuts = true;
      return;
    }
    if (ctrl && e.key === ",") {
      e.preventDefault();
      store.showSettings = true;
      return;
    }

    const ids = store.targetIds();
    const first = ids[0];
    if (e.key === "/") {
      e.preventDefault();
      document.getElementById("search")?.focus();
    } else if (ctrl && !e.shiftKey && e.key.toLowerCase() === "v") {
      e.preventDefault();
      pasteImport();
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
    } else if (e.key.toLowerCase() === "p" && !ctrl && !e.shiftKey && ids.length && store.view !== "trash") {
      actions.togglePin(ids);
    } else if (e.key.toLowerCase() === "e" && !ctrl && !e.shiftKey && ids.length && store.view !== "trash") {
      if (!actions.edit(ids)) return;
      e.preventDefault();
    } else if (e.key.toLowerCase() === "c" && !ctrl && !e.shiftKey && ids.length === 1 && store.view !== "trash") {
      const it = store.items[store.indexOf(ids[0])];
      if (!it || it.kind === "text" || it.kind === "audio") return;
      e.preventDefault();
      actions.addWords(it);
    } else if (e.key === "T" && e.shiftKey && !ctrl && store.items.length && store.view !== "trash") {
      e.preventDefault();
      store.tagMode = true;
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
  <div class="body">
    <Sidebar />
    <div class="right">
      <TopBar
        onImport={pickFiles}
        onNewText={() => {
          textDialogBody = "";
          textDialogOpen = true;
        }}
        onLink={() => (linkDialogOpen = true)}
      />
      <div class="content">
        <main>
          <LocationBar />
          <div class="gridwrap"><Grid onImport={pickFiles} /></div>
        </main>
        <Detail />
      </div>
    </div>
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
{#if store.duplicatesOpen}
  <DuplicatesDialog onClose={() => (store.duplicatesOpen = false)} />
{/if}
{#if linkDialogOpen}
  <LinkDialog onDone={addFromLink} />
{/if}
{#if textDialogOpen}
  <TextMemeDialog initialBody={textDialogBody} onClose={() => (textDialogOpen = false)} />
{/if}
{#if store.picker}
  <FolderPicker />
{/if}
{#if store.editId != null}
  {#key store.editId}<VideoEditor id={store.editId} />{/key}
{/if}
{#if store.textId != null}
  {#key store.textId}<MemeMaker id={store.textId} />{/key}
{/if}
{#if store.pictureIds}
  {#key store.pictureIds}<PictureEditor ids={store.pictureIds} />{/key}
{/if}
{#if store.showTemplates}
  <TemplatePick />
{/if}
{#if store.tagMode}
  <TagMode />
{/if}
{#if store.tagIds}
  <TagDialog />
{/if}
{#if store.showSettings}
  <SettingsDialog />
{/if}
{#if store.showShortcuts}
  <ShortcutsDialog />
{/if}
<Dialog />
<Toasts />

<style>
  .app {
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto;
    height: 100%;
  }
  .body {
    display: grid;
    grid-template-columns: 232px minmax(0, 1fr);
    min-height: 0;
  }
  .right {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
  }
  .content {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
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
    background: color-mix(in srgb, var(--bg) 82%, transparent);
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
