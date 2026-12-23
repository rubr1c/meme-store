import { SvelteSet } from "svelte/reactivity";
import {
  api,
  displayName,
  formatBytes,
  type Folder,
  type ImportProgress,
  type ItemSummary,
  type Kind,
  type KindStats,
  type LibraryInfo,
  type SavedSearch,
  type Sort,
  type TagCount,
} from "./api";

export type View = "all" | "recent" | "fav" | "pinned" | "templates" | "untagged" | "unfiled" | "local" | "trash";

/** Sidebar views. "tidy" ones sit under "Tidy up", next to Duplicates. */
export const VIEWS: { id: View; label: string; filter: string; group: "main" | "tidy" | "trash" }[] = [
  { id: "all", label: "All memes", filter: "", group: "main" },
  { id: "recent", label: "Recently used", filter: "is:recent", group: "main" },
  { id: "fav", label: "Favorites", filter: "is:fav", group: "main" },
  { id: "pinned", label: "Pinned", filter: "is:pinned", group: "main" },
  { id: "templates", label: "Templates", filter: "is:template", group: "main" },
  { id: "untagged", label: "No tags", filter: "is:untagged", group: "tidy" },
  { id: "unfiled", label: "No folder", filter: "folder:none", group: "tidy" },
  { id: "local", label: "Not on Discord", filter: "is:nodiscord", group: "tidy" },
  { id: "trash", label: "Trash", filter: "is:trash", group: "trash" },
];

/** Type tabs above the grid: they narrow whatever is being viewed. */
export const KINDS: { id: Kind | null; label: string }[] = [
  { id: null, label: "All" },
  { id: "image", label: "Images" },
  { id: "gif", label: "GIFs" },
  { id: "video", label: "Videos" },
  { id: "text", label: "Text" },
  { id: "audio", label: "Sounds" },
];

const PAGE = 400;

class AppStore {
  query = $state("");
  view = $state<View>("all");
  folderId = $state<number | null>(null);
  /** Only this type of meme, in whatever view or folder is open. */
  kind = $state<Kind | null>(null);
  sort = $state<Sort>("auto");

  items = $state<ItemSummary[]>([]);
  total = $state(0);
  loading = $state(false);
  /** Nothing matched exactly: these are close matches (OCR read a letter or two differently). */
  fuzzy = $state(false);
  /** Picture search (finding memes by what they show): its state, null until asked. */
  vision = $state<import("./api").VisionStatus | null>(null);
  visionReady = $derived(!!this.vision && this.vision.available && this.vision.installed && this.vision.on);
  /** Search by what the pictures show instead of by words. */
  look = $state(false);
  /** "More like this": only memes that look like this one are shown. */
  like = $state<{ id: number; name: string } | null>(null);
  /** What is listed was found by look (asked for, or because no words matched). */
  byLook = $state(false);
  /** The grid is scrolled away from the top (background changes then wait behind a button). */
  scrolled = $state(false);
  /** Memes added in the background while you were looking further down. */
  pendingNew = $state(0);
  /** The list changed in the background (without new memes, e.g. some were removed). */
  pendingChange = $state(false);
  /** Grid: square tiles, or rows that keep each meme's shape. */
  layout = $state<"grid" | "rows">((localStorage.getItem("layout") as "grid" | "rows") ?? "grid");
  showSettings = $state(false);
  /** "Start from a template" is open. */
  showTemplates = $state(false);
  showShortcuts = $state(false);
  /** Discord's upload limit for "Copy for Discord", in MB (10 without Nitro). */
  discordMb = $state(10);
  /** Tag mode (one meme at a time) is open. */
  tagMode = $state(false);
  /** The video open in the editor. */
  editId = $state<number | null>(null);
  /** The pictures open in the picture editor: the first is the meme, the rest are stitched to it. */
  pictureIds = $state<number[] | null>(null);
  /** Open the picture editor ready to type: top and bottom text (Add text, templates). */
  pictureText = false;
  /** The meme that is getting text on it (MemeMaker.svelte). */
  textId = $state<number | null>(null);
  /** Memes whose tags are being edited in the tag dialog (T). */
  tagIds = $state<number[] | null>(null);

  selected = new SvelteSet<number>();
  anchor = $state<number | null>(null);
  /** Select mode (tick boxes / "Select" button): plain clicks toggle. Ends with Done or Esc. */
  picking = $state(false);
  focusId = $state<number | null>(null);
  viewerId = $state<number | null>(null);
  /** Bumped whenever the focused item's details may have changed. */
  detailVersion = $state(0);

  folders = $state<Folder[]>([]);
  tags = $state<TagCount[]>([]);
  saved = $state<SavedSearch[]>([]);
  info = $state<LibraryInfo | null>(null);
  jobStats = $state<KindStats[]>([]);
  importProgress = $state<ImportProgress | null>(null);
  /** The upload to Discord that is running now, with its speed in bytes/s. */
  upload = $state<{ id: number; name: string; sent: number; total: number; rate: number; at: number; shrinking?: boolean } | null>(null);

  discord = $state<import("./api").DiscordStatus | null>(null);
  /** Groups of memes that look like the same meme (see Tidy up › Duplicates). */
  duplicates = $state<number[][]>([]);
  duplicatesOpen = $state(false);
  showDiscord = $state(false);

  tileSize = $state(Number(localStorage.getItem("tileSize") ?? 180));
  showJobs = $state(false);

  /** Open folder picker: put memes in folders, move them, or move a folder. */
  picker = $state<PickerState | null>(null);
  /** Folders used lately, newest first (shown at the top of the picker). */
  recentFolders = $state<number[]>(JSON.parse(localStorage.getItem("recentFolders") ?? "[]"));

  folderById = $derived(new Map(this.folders.map((f) => [f.id, f])));

  /** Full path of a folder for display, e.g. "Discord › #cars". */
  folderPath(id: number | null): string {
    if (id == null) return "Unfiled";
    const parts: string[] = [];
    let cur = this.folderById.get(id);
    for (let guard = 0; cur && guard < 32; guard++) {
      parts.unshift(cur.name);
      cur = cur.parent_id == null ? undefined : this.folderById.get(cur.parent_id);
    }
    return parts.join(" › ") || "folder";
  }

  /** Which sidebar folders are expanded. */
  openFolders = $state<Record<number, boolean>>(JSON.parse(localStorage.getItem("openFolders") ?? "{}"));

  setFolderOpen(id: number, open: boolean) {
    this.openFolders[id] = open;
    localStorage.setItem("openFolders", JSON.stringify(this.openFolders));
  }

  setAllFoldersOpen(open: boolean) {
    this.openFolders = open ? Object.fromEntries(this.folders.map((f) => [f.id, true])) : {};
    localStorage.setItem("openFolders", JSON.stringify(this.openFolders));
  }

  touchRecent(id: number) {
    this.recentFolders = [id, ...this.recentFolders.filter((x) => x !== id)].slice(0, 6);
    localStorage.setItem("recentFolders", JSON.stringify(this.recentFolders));
  }

  #searchSeq = 0;
  #sidebarAt = 0;
  #sidebarTimer: ReturnType<typeof setTimeout> | undefined;
  #index = new Map<number, number>();

  get effectiveQuery(): string {
    const v = VIEWS.find((x) => x.id === this.view)?.filter ?? "";
    return [v, this.kind ? `type:${this.kind}` : "", this.query.trim()].filter(Boolean).join(" ");
  }

  get selectedIds(): number[] {
    return [...this.selected];
  }

  get focused(): ItemSummary | undefined {
    if (this.focusId == null) return undefined;
    const i = this.#index.get(this.focusId);
    return i == null ? undefined : this.items[i];
  }

  #reindex() {
    this.#index = new Map(this.items.map((it, i) => [it.id, i]));
  }

  /** Run the current search. `keep` reloads as many items as are already loaded (for live refresh). */
  async search(keep = false) {
    const seq = ++this.#searchSeq;
    this.loading = true;
    const limit = keep ? Math.max(PAGE, this.items.length) : PAGE;
    try {
      const res = await api.search({ ...this.#request(), offset: 0, limit });
      if (seq !== this.#searchSeq) return;
      this.items = res.items;
      this.total = res.total;
      this.fuzzy = res.fuzzy;
      this.byLook = !!res.look;
      this.pendingNew = 0;
      this.pendingChange = false;
      this.#reindex();
      // Drop selections that are no longer visible.
      for (const id of [...this.selected]) if (!this.#index.has(id)) this.selected.delete(id);
      if (this.focusId != null && !this.#index.has(this.focusId)) this.focusId = null;
    } catch (e) {
      toast(String(e), "error");
    } finally {
      if (seq === this.#searchSeq) this.loading = false;
    }
  }

  async loadMore() {
    if (this.loading || this.items.length >= this.total) return;
    const seq = this.#searchSeq;
    this.loading = true;
    try {
      const res = await api.search({ ...this.#request(), offset: this.items.length, limit: PAGE });
      if (seq !== this.#searchSeq) return;
      this.items = [...this.items, ...res.items];
      this.total = res.total;
      this.#reindex();
    } finally {
      this.loading = false;
    }
  }

  /** What is shown has an order of its own (a search's best match, Recently used, Pinned,
   *  Templates, Trash, More like this); everything else starts with the most used memes. */
  get ownOrder(): boolean {
    const q = this.effectiveQuery;
    return this.like != null || /(^|\s)is:(trash|pinned|template|recent)\b/i.test(q) || q.split(/\s+/).some((w) => w && !w.startsWith("-") && !/^[a-z]+:/i.test(w));
  }

  #request() {
    return { query: this.effectiveQuery, folder_id: this.folderId, sort: this.sort === "auto" && !this.ownOrder ? "most_used" : this.sort, look: this.look && this.visionReady, like: this.like?.id ?? null };
  }
  /** What the grid is showing (view, folder, search, sort), for things that go through it. */
  currentRequest() {
    return this.#request();
  }

  /**
   * Something changed in the background (an import, a download). If you're at the top of the
   * list and not in the middle of something, the list updates; otherwise a button offers the
   * new memes, so nothing moves under the pointer.
   *
   * `mine`: memes you just added (a link, an import, a watched folder) show at once unless
   * you're scrolled down or looking at something full screen. A meme you merely clicked never
   * holds the list back; a pick of several does, for background changes such as a Discord sync.
   */
  async backgroundRefresh(mine = false) {
    this.refreshSidebarSoon();
    const open = this.viewerId != null || this.tagIds != null || this.tagMode || this.editId != null || this.textId != null || this.pictureIds != null;
    const busy = open || this.scrolled || (!mine && (this.picking || this.selected.size > 1));
    if (!busy) return this.search();
    const probe = Math.min(60, this.items.length);
    const seq = this.#searchSeq;
    try {
      const res = await api.search({ ...this.#request(), offset: 0, limit: Math.max(1, probe) });
      // A search that started meanwhile already shows the change.
      if (seq !== this.#searchSeq) return;
      const sameTop = res.items.slice(0, probe).every((it, i) => this.items[i]?.id === it.id);
      if (res.total > this.total) this.pendingNew = res.total - this.total;
      else if (res.total !== this.total || !sameTop) this.pendingChange = true;
    } catch {
      /* the next change tries again */
    }
  }

  /** Show what changed in the background, from the top. */
  showPending() {
    this.pendingNew = 0;
    this.pendingChange = false;
    this.search();
    this.scrollToTop?.();
  }
  scrollToTop: (() => void) | null = null;

  /** Refresh the sidebar, at most every 2 seconds while things keep changing. */
  refreshSidebarSoon() {
    if (this.#sidebarTimer) return;
    const wait = Math.max(0, this.#sidebarAt + 2000 - Date.now());
    this.#sidebarTimer = setTimeout(() => {
      this.#sidebarTimer = undefined;
      this.refreshSidebar();
    }, wait);
  }

  setLayout(layout: "grid" | "rows") {
    this.layout = layout;
    localStorage.setItem("layout", layout);
  }

  patchItem(id: number, patch: Partial<ItemSummary>) {
    const i = this.#index.get(id);
    if (i != null) this.items[i] = { ...this.items[i], ...patch };
  }

  /** One video, GIF or picture can be edited; several pictures can be stitched together. */
  canEdit(ids: number[]): boolean {
    const list = ids.map((id) => this.items[this.indexOf(id)]);
    if (list.length === 1) return !!list[0] && ["video", "gif", "image"].includes(list[0].kind);
    return list.length > 1 && list.length <= 12 && list.every((it) => it?.kind === "image");
  }

  indexOf(id: number): number {
    return this.#index.get(id) ?? -1;
  }

  async refreshSidebar() {
    this.#sidebarAt = Date.now();
    const [folders, tags, saved, info, jobStats] = await Promise.all([
      api.listFolders(),
      api.listTags(),
      api.listSavedSearches(),
      api.libraryInfo(),
      api.jobStats(),
    ]);
    this.folders = folders;
    this.tags = tags;
    this.saved = saved;
    this.info = info;
    this.jobStats = jobStats;
    this.refreshDuplicates();
  }

  async refreshDuplicates() {
    try {
      this.duplicates = await api.duplicateGroups();
    } catch {
      this.duplicates = [];
    }
  }

  async refreshDiscord() {
    try {
      this.discord = await api.discordStatus();
    } catch {
      /* ignore */
    }
  }

  async refreshJobs() {
    this.jobStats = await api.jobStats();
  }

  /** Too big to send on Discord as it is. */
  tooBigForDiscord(it: ItemSummary | undefined): boolean {
    return !!it && it.kind !== "text" && it.size > this.discordMb * 1_048_576;
  }

  async refreshAll() {
    await Promise.all([this.search(true), this.refreshSidebar()]);
    this.detailVersion++;
  }

  /** What is being looked at, kept so a window that was freed in the tray comes back on it. */
  keepPlace() {
    localStorage.setItem("place", JSON.stringify({ view: this.view, folderId: this.folderId, kind: this.kind, sort: this.sort, query: this.query }));
  }
  /** The window was made again after it was freed in the tray: go back to where it was. */
  resumePlace() {
    if (!(window as { __MEME_RESUME__?: boolean }).__MEME_RESUME__) return;
    try {
      const p = JSON.parse(localStorage.getItem("place") ?? "null");
      if (!p) return;
      if (VIEWS.some((v) => v.id === p.view)) this.view = p.view;
      if (typeof p.folderId === "number") this.folderId = p.folderId;
      if (KINDS.some((k) => k.id === p.kind)) this.kind = p.kind;
      // Sorts that are gone: "added" became the meme's own date, most used is the default.
      const was: Record<string, Sort> = { newest: "posted_newest", oldest: "posted_oldest", random: "auto", most_used: "auto" };
      if (typeof p.sort === "string") this.sort = was[p.sort] ?? p.sort;
      if (typeof p.query === "string") this.query = p.query;
    } catch {
      // start on All memes
    }
  }

  // -------------------------------------------------------------- navigation

  /** The view, folder or type being looked at, or "" for everything. */
  get scopeName(): string {
    if (this.folderId != null) return this.folderById.get(this.folderId)?.name ?? "";
    if (this.view !== "all") return VIEWS.find((v) => v.id === this.view)?.label ?? "";
    return KINDS.find((k) => k.id != null && k.id === this.kind)?.label ?? "";
  }

  /** Show the memes that look like this one. */
  moreLike(it: ItemSummary) {
    this.like = { id: it.id, name: displayName(it) };
    this.view = "all";
    this.folderId = null;
    this.kind = null;
    this.query = "";
    this.viewerId = null;
    this.search();
  }
  setLook(on: boolean) {
    this.look = on;
    this.search();
  }

  setView(v: View) {
    this.like = null;
    this.view = v;
    this.folderId = null;
    this.kind = null;
    this.search();
  }

  setFolder(id: number | null) {
    this.like = null;
    this.folderId = id;
    this.view = "all";
    this.kind = null;
    this.search();
  }

  setKind(k: Kind | null) {
    this.kind = k;
    this.search();
  }

  setTileSize(px: number) {
    this.tileSize = Math.min(360, Math.max(110, px));
    localStorage.setItem("tileSize", String(this.tileSize));
  }

  setQuery(q: string) {
    this.query = q;
    this.search();
  }

  // -------------------------------------------------------------- selection

  /**
   * - single: only this one
   * - toggle: add or remove this one, keep the rest (Ctrl+click, the tick box, a click in select mode)
   * - range: everything from the anchor to here, replacing the selection (Shift+click)
   * - range-add: everything from the anchor to here, added to the selection (Ctrl+Shift+click,
   *   Shift+click in select mode)
   */
  select(id: number, mode: "single" | "toggle" | "range" | "range-add" = "single") {
    if (mode === "toggle") {
      if (this.selected.has(id)) this.selected.delete(id);
      else this.selected.add(id);
      this.anchor = id;
    } else if ((mode === "range" || mode === "range-add") && this.anchor != null) {
      const a = this.indexOf(this.anchor);
      const b = this.indexOf(id);
      if (a >= 0 && b >= 0) {
        if (mode === "range") this.selected.clear();
        for (let i = Math.min(a, b); i <= Math.max(a, b); i++) this.selected.add(this.items[i].id);
      }
    } else if (mode === "range-add") {
      this.selected.add(id);
      this.anchor = id;
    } else {
      this.selected.clear();
      this.selected.add(id);
      this.anchor = id;
    }
    this.focusId = id;
  }

  selectAll() {
    for (const it of this.items) this.selected.add(it.id);
  }

  clearSelection() {
    this.selected.clear();
    this.anchor = null;
    this.picking = false;
  }

  /** Select mode: a plain click adds or removes a meme instead of selecting only that one. */
  startPicking() {
    this.picking = true;
  }

  /** Items an action should apply to: the selection, or the focused item. */
  targetIds(id?: number): number[] {
    if (id != null && !this.selected.has(id)) return [id];
    if (this.selected.size) return this.selectedIds;
    return this.focusId != null ? [this.focusId] : [];
  }
}

export const store = new AppStore();

// ------------------------------------------------------------------ toasts

export interface PickerState {
  mode: "add" | "move" | "folder";
  /** Memes (add/move) or the single folder being moved (folder). */
  ids: number[];
}

export interface Toast {
  id: number;
  text: string;
  kind: "info" | "success" | "error";
  action?: { label: string; run: () => void };
  ms: number;
}

export const toasts = $state<Toast[]>([]);
/** After a copy: the "Recently used" view, if open, shows it at the top. */
function usedSomething() {
  if (store.view === "recent") store.search(true);
}
let copyingLinks = false;
let toastSeq = 0;
const toastTimers = new Map<number, ReturnType<typeof setTimeout>>();

function dropToast(id: number) {
  toastTimers.delete(id);
  const i = toasts.findIndex((t) => t.id === id);
  if (i >= 0) toasts.splice(i, 1);
}

/** Remove "working on it" toasts once the work is done. */
function dropToastsLike(start: string) {
  for (const t of toasts.filter((x) => x.text.startsWith(start))) {
    clearTimeout(toastTimers.get(t.id));
    dropToast(t.id);
  }
}

/** Toasts with an action (Undo) stay at least 12 s, and don't go away while the pointer is on them. */
export function toast(text: string, kind: Toast["kind"] = "info", ms = 2600, action?: Toast["action"]) {
  const id = ++toastSeq;
  toasts.push({ id, text, kind, action, ms: action ? Math.max(ms, 12000) : kind === "error" ? Math.max(ms, 6000) : ms });
  holdToast(id, false);
}

export function holdToast(id: number, hold: boolean) {
  clearTimeout(toastTimers.get(id));
  const t = toasts.find((x) => x.id === id);
  if (!t) return;
  if (hold) toastTimers.delete(id);
  else toastTimers.set(id, setTimeout(() => dropToast(id), t.ms));
}

// ------------------------------------------------------------------ dialogs

export interface DialogState {
  kind: "prompt" | "confirm";
  title: string;
  message?: string;
  value: string;
  placeholder?: string;
  confirmLabel: string;
  danger: boolean;
  resolve: (v: string | null) => void;
}

export const dialog = $state<{ current: DialogState | null }>({ current: null });

export function prompt(title: string, value = "", opts: { placeholder?: string; confirmLabel?: string; message?: string } = {}) {
  return new Promise<string | null>((resolve) => {
    dialog.current = {
      kind: "prompt",
      title,
      value,
      message: opts.message,
      placeholder: opts.placeholder,
      confirmLabel: opts.confirmLabel ?? "OK",
      danger: false,
      resolve,
    };
  });
}

export function confirm(title: string, message: string, opts: { confirmLabel?: string; danger?: boolean } = {}) {
  return new Promise<boolean>((resolve) => {
    dialog.current = {
      kind: "confirm",
      title,
      message,
      value: "",
      confirmLabel: opts.confirmLabel ?? "OK",
      danger: opts.danger ?? false,
      resolve: (v) => resolve(v !== null),
    };
  });
}

/** Shared action helpers used by the grid, context menu, detail panel and shortcuts. */
export const actions = {
  /** Open the editor that fits: videos and GIFs, or pictures (several are stitched). */
  /** Put text on a meme: pictures get the picture editor, GIFs and videos the meme maker. */
  addWords(it: { id: number; kind: string }) {
    if (it.kind === "image") {
      store.pictureText = true;
      store.pictureIds = [it.id];
    } else store.textId = it.id;
  },
  edit(ids: number[]): boolean {
    if (!store.canEdit(ids)) return false;
    const first = store.items[store.indexOf(ids[0])];
    if (first.kind === "image") store.pictureIds = [...ids];
    else store.editId = first.id;
    return true;
  },
  async copyFiles(ids: number[]) {
    const textOnly = ids.map((id) => store.items[store.indexOf(id)]).filter(Boolean);
    if (textOnly.length === 1 && textOnly[0].kind === "text") return actions.copyText(textOnly[0].id);
    try {
      const n = await api.copyFiles(ids);
      const big = textOnly.length === 1 && store.tooBigForDiscord(textOnly[0]) ? textOnly[0] : null;
      if (big)
        toast(`File copied, but it's ${formatBytes(big.size)}: over Discord's ${store.discordMb} MB`, "info", 8000, {
          label: "Shrink it",
          run: () => actions.copyForDiscord(big.id),
        });
      else toast(n === 1 ? "File copied — paste it in Discord" : `${n} files copied`, "success");
      usedSomething();
    } catch (e) {
      toast(String(e), "error");
    }
  },
  /** Copy a copy that fits Discord's limit (made smaller if needed). */
  async copyForDiscord(id: number) {
    const it = store.items[store.indexOf(id)];
    const slow = it && store.tooBigForDiscord(it) ? setTimeout(() => toast(`Making it fit ${store.discordMb} MB…`, "info", 60000), 150) : undefined;
    try {
      const r = await api.copyForDiscord(id);
      dropToastsLike("Making it fit");
      toast(
        r.shrunk ? `Copied at ${formatBytes(r.size)} (was ${formatBytes(r.original)}) — paste it in Discord` : "It already fits — file copied",
        "success",
        4000,
      );
      usedSomething();
    } catch (e) {
      dropToastsLike("Making it fit");
      toast(String(e), "error");
    } finally {
      clearTimeout(slow);
    }
  },
  /** Copy a GIF (or a video, as a GIF) so that WhatsApp plays it: it makes a still picture of a pasted .gif. */
  async copyGifMp4(id: number) {
    const slow = setTimeout(() => toast("Making it for WhatsApp…", "info", 60000), 250);
    try {
      await api.copyGifMp4(id);
      dropToastsLike("Making it for WhatsApp");
      toast("Copied — paste it in WhatsApp", "success");
      usedSomething();
    } catch (e) {
      dropToastsLike("Making it for WhatsApp");
      toast(String(e), "error");
    } finally {
      clearTimeout(slow);
    }
  },
  async copyDiscordLinks(ids: number[]) {
    if (!ids.length) return;
    // Clicking again while a copy is still running does nothing (no pile of toasts later).
    if (copyingLinks) return;
    copyingLinks = true;
    const slow = setTimeout(() => toast("Getting the Discord link…", "info", 2000), 300);
    try {
      const r = await api.copyDiscordLinks(ids);
      const parts: string[] = [];
      if (r.copied) parts.push(r.copied === 1 ? "Discord link copied — paste it in any channel" : `${r.copied} Discord links copied`);
      if (r.uploading) parts.push(`${r.uploading} not on Discord yet, uploading in the background (try again in a bit)`);
      if (r.missing) parts.push(`${r.missing} not on Discord (pick a vault channel in Discord settings to upload)`);
      toast(parts.join(" · "), r.copied ? "success" : "info", 4000);
      if (r.copied) usedSomething();
      if (r.uploading) store.refreshJobs();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      clearTimeout(slow);
      copyingLinks = false;
    }
  },
  async copyImage(id: number) {
    try {
      await api.copyImage(id);
      toast("Image copied", "success");
      usedSomething();
    } catch (e) {
      toast(String(e), "error");
    }
  },
  async copyText(id: number) {
    const d = await api.getItem(id);
    const text = d.text_body || d.ocr_text || d.title;
    if (!text) return toast("No text to copy", "error");
    await api.copyText(text);
    toast("Text copied", "success");
    await api.markUsed([id]);
    usedSomething();
  },
  async toggleFavorite(ids: number[]) {
    if (!ids.length) return;
    const first = store.items[store.indexOf(ids[0])];
    const fav = !(first?.favorite ?? false);
    await api.setFavorite(ids, fav);
    for (const id of ids) store.patchItem(id, { favorite: fav });
    store.detailVersion++;
    if (store.view === "fav") store.search(true);
  },
  /** Pin to the top of the quick picker, or take off it (all of `ids` follow the first). */
  async togglePin(ids: number[]) {
    if (!ids.length) return;
    const first = store.items[store.indexOf(ids[0])];
    const pin = !(first?.pinned ?? false);
    try {
      await api.setPinned(ids, pin);
    } catch (e) {
      return toast(String(e), "error");
    }
    for (const id of ids) store.patchItem(id, { pinned: pin });
    store.detailVersion++;
    toast(pin ? "Pinned to the top of the quick picker" : "Unpinned", "success", 3000);
    await store.refreshSidebar();
    if (store.view === "pinned") store.search(true);
  },
  /** A video's sound as a meme of its own. */
  async saveSound(id: number) {
    const slow = setTimeout(() => toast("Saving the sound…", "info", 60000), 400);
    try {
      const made = await api.saveSound(id);
      dropToastsLike("Saving the sound");
      await store.refreshAll();
      toast("Saved the sound as a new meme", "success", 8000, {
        label: "Undo",
        run: async () => {
          await api.trashItems([made]);
          await store.refreshAll();
        },
      });
    } catch (e) {
      dropToastsLike("Saving the sound");
      toast(String(e), "error");
    } finally {
      clearTimeout(slow);
    }
  },
  /** Open the tag editor (T): suggestions from your tags, changes apply right away. */
  addTags(ids: number[]) {
    if (ids.length) store.tagIds = [...ids];
  },
  async copyFrame(id: number, atMs: number) {
    try {
      await api.copyVideoFrame(id, Math.max(0, Math.round(atMs)));
      toast("Frame copied as a picture", "success");
      usedSomething();
    } catch (e) {
      toast(String(e), "error");
    }
  },
  /** Move memes out of the folder being viewed (or out of every folder) into `folderId`. */
  async moveTo(ids: number[], folderId: number | null) {
    if (!ids.length) return;
    const from = store.folderId;
    if (folderId != null && folderId === from) return;
    await withUndo(ids, () => api.moveItems(ids, from, folderId), folderId == null
      ? from == null ? `Took ${count(ids)} out of all folders` : `Took ${count(ids)} out of ${store.folderPath(from)}`
      : `Moved ${count(ids)} to ${store.folderPath(folderId)}`);
    if (folderId != null) store.touchRecent(folderId);
  },
  /** Also put memes in these folders. The file is stored once whatever the number of folders. */
  async addToFolders(ids: number[], folderIds: number[]) {
    if (!ids.length || !folderIds.length) return;
    const names = folderIds.map((f) => store.folderPath(f)).join(", ");
    await withUndo(ids, () => api.addToFolders(ids, folderIds), `Added ${count(ids)} to ${names}`);
    folderIds.forEach((f) => store.touchRecent(f));
  },
  async removeFromFolder(ids: number[], folderId: number) {
    if (!ids.length) return;
    await withUndo(ids, () => api.removeFromFolders(ids, [folderId]), `Removed ${count(ids)} from ${store.folderPath(folderId)}`);
  },
  openPicker(mode: PickerState["mode"], ids: number[]) {
    if (ids.length) store.picker = { mode, ids };
  },
  /** Delete: to the trash (with Undo), or for good when already in the trash. */
  async remove(ids: number[]) {
    if (!ids.length) return;
    if (store.view === "trash") return actions.deleteForever(ids);
    await api.trashItems(ids);
    store.clearSelection();
    await store.refreshAll();
    toast(`Moved ${count(ids)} to the trash`, "success", 8000, {
      label: "Undo",
      run: async () => {
        await api.restoreItems(ids);
        await store.refreshAll();
      },
    });
  },
  async restore(ids: number[]) {
    if (!ids.length) return;
    await api.restoreItems(ids);
    store.clearSelection();
    toast(`Restored ${count(ids)}`, "success");
    await store.refreshAll();
  },
  async deleteForever(ids: number[]) {
    if (!ids.length) return;
    const ok = await confirm(
      ids.length === 1 ? "Delete this meme for good?" : `Delete ${ids.length} memes for good?`,
      "The library copy and thumbnail are deleted and can't be brought back. A copy on Discord stays there. Originals elsewhere on your disk are not touched.",
      { confirmLabel: "Delete for good", danger: true },
    );
    if (!ok) return;
    await api.deleteItems(ids);
    store.clearSelection();
    toast(`Deleted ${count(ids)} for good`, "success");
    await store.refreshAll();
  },
  async emptyTrash() {
    const n = store.info?.stats.trashed ?? store.total;
    const ok = await confirm(
      `Empty the trash (${count(Array(n))})?`,
      "They are deleted for good. Memes left in the trash go by themselves after 30 days anyway.",
      { confirmLabel: "Empty trash", danger: true },
    );
    if (!ok) return;
    const done = await api.emptyTrash();
    store.clearSelection();
    toast(`Deleted ${count(Array(done))} for good`, "success");
    await store.refreshAll();
  },
  /** "Not on Discord" › Upload now: queue what is missing and try failed uploads again. */
  async uploadMissing() {
    try {
      const n = await api.discordUploadMissing();
      toast(n ? `Uploading ${count(Array(n))} to the vault in the background` : "Nothing left to upload", n ? "info" : "success");
      store.refreshJobs();
    } catch (e) {
      toast(String(e), "error");
    }
  },
};

function count(ids: number[]) {
  return ids.length === 1 ? "1 meme" : `${ids.length} memes`;
}

/** Run a folder change and offer Undo, which puts every meme back exactly where it was. */
async function withUndo(ids: number[], change: () => Promise<void>, message: string) {
  try {
    const before = await api.itemMemberships(ids);
    await change();
    toast(message, "success", 6000, {
      label: "Undo",
      run: async () => {
        await api.setMemberships(ids, before);
        toast("Undone");
        await store.refreshAll();
      },
    });
  } catch (e) {
    toast(String(e), "error");
  }
  await store.refreshAll();
}
