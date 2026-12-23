import { invoke, convertFileSrc } from "@tauri-apps/api/core";

export type Kind = "image" | "gif" | "video" | "text" | "audio";
export type Sort = "auto" | "newest" | "oldest" | "posted_newest" | "posted_oldest" | "title" | "largest" | "random" | "most_used" | "frecent";

export interface ItemSummary {
  id: number;
  kind: Kind;
  ext: string;
  width: number | null;
  height: number | null;
  duration_ms: number | null;
  title: string;
  source_name: string;
  favorite: boolean;
  media_path: string | null;
  thumb_path: string | null;
  text_preview: string;
  on_discord: boolean;
  /** File size in bytes. */
  size: number;
  /** Pinned to the top of the quick picker. */
  pinned: boolean;
  /** A blank meme to start from in the meme maker. */
  template: boolean;
}

/** The video editor's effects. Times are ms; `holds[i]` > 0 makes clip `i` a freeze frame. */
export interface EditFx {
  holds: number[];
  /** 0 = as it plays, 1 = backwards, 2 = there and back. */
  reverse: number;
  fry: number;
  bass: number;
  zoom: { x: number; y: number; scale: number; from_ms: number; to_ms: number } | null;
  music: { id: number; volume: number; at_ms: number } | null;
  as_gif: boolean;
}

/** A popular blank meme from the internet (not in the library until it is picked). */
export interface PopularTemplate { id: string; name: string; url: string; width: number; height: number }

/** A GIF from the picker's GIF search. Not a meme: it has no item, folders or tags. */
export interface Gif {
  id: string; title: string; url: string;
  /** Web addresses of the same animation. */
  mp4: string; gif: string; webp: string;
  width: number; height: number;
  favorite: boolean;
  /** The app's own copies (favorites). */
  mp4_path: string | null; webp_path: string | null;
}
/** The app the picker was opened from: "chat" is WhatsApp or Telegram. */
export type PickerTarget = "chat" | "discord" | "other" | "unknown";

export interface ItemTag { name: string; source: string }
export interface FolderRef { id: number; name: string }
export interface ItemFolder { id: number; name: string; path: string }
export interface DiscordRef {
  id: number; guild_id: string; channel_id: string; message_id: string; attachment_id: string;
  filename: string; cdn_url: string; url_expires_at: number | null; origin: "imported" | "uploaded"; posted_at: number;
  /** Size of the copy on Discord. */
  size: number;
  /** The copy on Discord is a smaller version: the file was over the upload limit. */
  shrunk: boolean;
}

export interface ItemDetail extends ItemSummary {
  hash: string | null;
  size: number;
  note: string;
  text_body: string;
  folders: ItemFolder[];
  tags: ItemTag[];
  ocr_text: string | null;
  discord: DiscordRef[];
  /** For a meme with no copy on Discord: where its upload to the vault stands. */
  upload_state: "queued" | "running" | "failed" | null;
  /** Why the upload failed. */
  upload_error: string | null;
  created_at: number;
  added_at: number;
  /** A template's text boxes, as the meme maker wrote them (JSON). */
  template_layout: string | null;
}

export interface Folder { id: number; parent_id: number | null; name: string; count: number }
export interface TagCount { id: number; name: string; count: number }
export interface SavedSearch { id: number; name: string; query: string }
export interface LibraryStats {
  items: number; images: number; gifs: number; videos: number; texts: number;
  favorites: number; untagged: number; unfiled: number; on_discord: number; bytes: number;
  /** Memes with a file (not text memes) that have no copy on Discord. */
  not_on_discord: number;
  sounds: number;
  /** Memes pinned to the top of the quick picker. */
  pinned: number;
  /** Blank memes kept as templates. */
  templates: number;
  /** In the trash (not counted in the others). */
  trashed: number;
}
export interface LibraryInfo { root: string; stats: LibraryStats; ffmpeg: boolean; ocr: string | null }
export interface KindStats { kind: string; queued: number; running: number; failed: number }
export interface FailedJob { id: number; kind: string; item_id: number | null; attempts: number; last_error: string | null; payload: unknown }
export type PasteResult =
  | { kind: "files"; count: number }
  | { kind: "links"; count: number }
  | { kind: "image"; id: number; added: boolean }
  | { kind: "text"; text: string }
  | { kind: "nothing" };
export interface ImportProgress {
  running: boolean; total: number; done: number; added: number; duplicates: number; skipped: number;
  current: string; errors: string[];
}
export interface SearchRequest {
  query: string;
  folder_id: number | null;
  sort: Sort;
  offset: number;
  limit: number;
  seed?: number;
  /** Search by what the pictures show instead of by their words (picture search). */
  look?: boolean;
  /** Memes that look like this one. */
  like?: number | null;
  /** When the words find few memes, add the ones that show them (the quick picker). */
  fill?: boolean;
}
/** `look`: found by what the pictures show, not by words. */
export interface SearchResult { items: ItemSummary[]; total: number; fuzzy: boolean; look?: boolean }
/** Picture search: finding memes by what they show. */
export interface VisionStatus {
  /** This build can do it. */
  available: boolean;
  /** The model is downloaded. */
  installed: boolean;
  on: boolean;
  /** 0 to 1 while the model downloads. */
  downloading: number | null;
  error: string | null;
  /** Memes looked at so far / memes with a picture. */
  known: number;
  total: number;
  size_mb: number;
}
/** A folder Meme Store watches: new memes saved there are imported into `folder_id`. */
export interface WatchFolder { path: string; folder_id: number | null; since: number }
export interface ItemPatch { title?: string; note?: string; text_body?: string; favorite?: boolean }

export interface DiscordUser { id: string; username: string; bot: boolean }
export interface DiscordGuild { id: string; name: string; premium_tier: number | null }
export interface DiscordChannel { id: string; type: number; name: string | null; parent_id: string | null; position: number | null }
export interface DiscordSettings {
  guild_id: string | null; guild_name: string | null; vault_channel_id: string | null; auto_upload: boolean; folder_root: string;
  max_download_mb: number; keep_watching: boolean;
  /** Import a channel's threads with it, and the posts of forum channels. */
  threads: boolean;
  /** A meme over the upload limit goes to the vault as a smaller copy. */
  shrink_big: boolean;
}
export interface ChannelCursor {
  channel_id: string; guild_id: string; name: string; oldest_seen_id: string | null; newest_seen_id: string | null;
  backfill_done: boolean; watch: boolean; found: number; downloaded: number;
}
export interface SyncStatus {
  running: boolean; phase: string; channel: string; messages_scanned: number; queued: number;
  last_error: string | null; last_sync_at: number | null;
}
export interface DiscordStatus {
  connected: boolean; has_token: boolean; bot: DiscordUser | null; invite_url: string | null;
  settings: DiscordSettings; channels: ChannelCursor[]; sync: SyncStatus; upload_limit: number;
  backup: BackupStatus; skipped: [number, number]; commands: DiscordCommands;
}
/** Switches for using the bot from inside Discord. */
export interface BotSettings { on: boolean; everyone: boolean; inbox_channel_id: string | null }
/** Whether `/meme` and "Save to Meme Store" work right now. */
export interface CommandsStatus {
  state: "" | "off" | "connecting" | "listening" | "error"; error: string | null;
  /** The bot can be added to an account, so it also works in DMs and other servers. */
  user_install: boolean; install_url: string | null;
  /** New inbox posts are read at once (otherwise every 2 minutes). */
  instant_inbox: boolean;
}
export interface DiscordCommands extends CommandsStatus { settings: BotSettings }
export interface BackupStatus {
  enabled: boolean; interval_days: number; last_at: number | null; last_size: number; last_error: string | null; pending_changes: number;
}
export interface BackupEntry { message_id: string; filename: string; size: number; created_at: number }

export const api = {
  libraryInfo: () => invoke<LibraryInfo>("library_info"),
  search: (req: SearchRequest) => invoke<SearchResult>("search", { req }),
  getItem: (id: number) => invoke<ItemDetail>("get_item", { id }),
  updateItem: (id: number, patch: ItemPatch) => invoke<void>("update_item", { id, patch }),
  setFavorite: (ids: number[], favorite: boolean) => invoke<void>("set_favorite", { ids, favorite }),
  /** Pin memes to the top of the quick picker, or take them off it. */
  setPinned: (ids: number[], pinned: boolean) => invoke<void>("set_pinned", { ids, pinned }),
  /** Save a video's sound as a new meme (an MP3); resolves to its id. */
  saveSound: (id: number) => invoke<number>("save_sound", { id }),
  addTags: (ids: number[], tags: string[]) => invoke<void>("add_tags", { ids, tags }),
  removeTags: (ids: number[], tags: string[]) => invoke<void>("remove_tags", { ids, tags }),
  moveItems: (ids: number[], fromFolderId: number | null, folderId: number | null) =>
    invoke<void>("move_items", { ids, fromFolderId, folderId }),
  addToFolders: (ids: number[], folderIds: number[]) => invoke<void>("add_to_folders", { ids, folderIds }),
  removeFromFolders: (ids: number[], folderIds: number[]) => invoke<void>("remove_from_folders", { ids, folderIds }),
  itemMemberships: (ids: number[]) => invoke<[number, number][]>("item_memberships", { ids }),
  setMemberships: (ids: number[], pairs: [number, number][]) => invoke<void>("set_memberships", { ids, pairs }),
  folderCountsFor: (ids: number[]) => invoke<[number, number][]>("folder_counts_for", { ids }),
  /** Delete for good (from the trash). */
  deleteItems: (ids: number[]) => invoke<number>("delete_items", { ids }),
  trashItems: (ids: number[]) => invoke<number>("trash_items", { ids }),
  restoreItems: (ids: number[]) => invoke<number>("restore_items", { ids }),
  emptyTrash: () => invoke<number>("empty_trash"),
  /** Copy so it fits Discord's limit: the file, or a shrunk copy of it. */
  editVideo: (
    id: number,
    edit: { keep: [number, number][]; mute: boolean; crop: [number, number, number, number] | null; speed: number; curve?: [number, number][] | null; fx?: EditFx | null },
    replace: boolean,
  ) => invoke<{ id: number; replaced: boolean }>("edit_video", { id, ...edit, replace }),
  /** A picture (as the editor made it, base64; or the meme's own file) with a sound under it: a new video meme. */
  pictureWithSound: (id: number, data: string | null, sound: number) => invoke<number>("picture_with_sound", { id, data, sound }),
  /** What the editor plays for a GIF: an MP4 made from it. */
  editSource: (id: number) => invoke<string>("edit_source", { id }),
  /** Put drawn text (a base64 PNG of w × (h + bar)) on a meme; returns the new meme's id. */
  addText: (id: number, overlay: string, w: number, h: number, bar: number) => invoke<number>("add_text", { id, overlay, w, h, bar }),
  /** Save a picture from the picture editor (the finished file in base64); returns the new meme's id. */
  addPicture: (id: number, data: string, ext: string, replace: boolean) => invoke<number>("add_picture", { id, data, ext, replace }),
  /** Make a meme a template (or not); `layout` is the meme maker's text boxes as JSON. */
  templateSet: (id: number, on: boolean, layout: string | null = null) => invoke<void>("template_set", { id, on, layout }),
  templatePopular: () => invoke<PopularTemplate[]>("template_popular"),
  /** Add a popular template to the library; resolves to the meme's id. */
  templateAdd: (url: string, name: string) => invoke<number>("template_add", { url, name }),
  videoStrip: (id: number) => invoke<string | null>("video_strip", { id }),
  copyForDiscord: (id: number) => invoke<{ shrunk: boolean; size: number; original: number; limit_mb: number }>("copy_for_discord", { id }),
  discordCopyLimit: () => invoke<number>("discord_copy_limit"),
  setDiscordCopyLimit: (mb: number) => invoke<number>("set_discord_copy_limit", { mb }),
  createTextItem: (title: string, body: string, folderId: number | null, tags: string[]) =>
    invoke<number>("create_text_item", { title, body, folderId, tags }),

  listFolders: () => invoke<Folder[]>("list_folders"),
  createFolder: (name: string, parentId: number | null) => invoke<number>("create_folder", { name, parentId }),
  renameFolder: (id: number, name: string) => invoke<void>("rename_folder", { id, name }),
  moveFolder: (id: number, parentId: number | null) => invoke<void>("move_folder", { id, parentId }),
  deleteFolder: (id: number) => invoke<void>("delete_folder", { id }),

  listTags: () => invoke<TagCount[]>("list_tags"),
  renameTag: (id: number, name: string) => invoke<void>("rename_tag", { id, name }),
  deleteTag: (id: number) => invoke<void>("delete_tag", { id }),
  listSavedSearches: () => invoke<SavedSearch[]>("list_saved_searches"),
  saveSearch: (name: string, query: string) => invoke<number>("save_search", { name, query }),
  deleteSavedSearch: (id: number) => invoke<void>("delete_saved_search", { id }),

  rescanText: (ids: number[]) => invoke<number>("rescan_text", { ids }),
  setOcrText: (id: number, text: string) => invoke<void>("set_ocr_text", { id, text }),

  jobStats: () => invoke<KindStats[]>("job_stats"),
  failedJobs: () => invoke<FailedJob[]>("failed_jobs"),
  retryFailedJobs: (kind: string | null = null) => invoke<number>("retry_failed_jobs", { kind }),
  clearFailedJobs: (kind: string | null = null) => invoke<number>("clear_failed_jobs", { kind }),

  importPaths: (paths: string[], folderId: number | null, tags: string[] = []) =>
    invoke<void>("import_paths", { paths, folderId, tags }),
  importStatus: () => invoke<ImportProgress>("import_status"),
  /** Queue downloads for every link in the text; returns how many were queued. */
  /** `clip`: keep only a part of the video (either end may be left open). */
  importLinks: (text: string, folderId: number | null, tags: string[] = [], clip: { start_ms: number | null; end_ms: number | null } | null = null) =>
    invoke<number>("import_links", { text, folderId, tags, clip }),
  /** Import whatever is on the clipboard (files, links, a picture) into the folder. */
  pasteImport: (folderId: number | null) => invoke<PasteResult>("paste_import", { folderId }),

  copyFiles: (ids: number[]) => invoke<number>("copy_files", { ids }),
  copyImage: (id: number) => invoke<void>("copy_image", { id }),
  copyText: (text: string) => invoke<void>("copy_text", { text }),
  discordStatus: () => invoke<DiscordStatus>("discord_status"),
  discordConnect: (token: string) => invoke<DiscordUser>("discord_connect", { token }),
  discordDisconnect: () => invoke<void>("discord_disconnect"),
  discordGuilds: () => invoke<DiscordGuild[]>("discord_guilds"),
  discordChannels: (guildId: string) => invoke<DiscordChannel[]>("discord_channels", { guildId }),
  discordSaveSettings: (settings: DiscordSettings, channels: { id: string; name: string; type: number }[]) =>
    invoke<void>("discord_save_settings", { settings, channels }),
  /** Send every meme with no copy on Discord to the vault now; returns how many are waiting. */
  discordUploadMissing: () => invoke<number>("discord_upload_missing"),
  discordSyncNow: () => invoke<void>("discord_sync_now"),
  discordSetCommands: (settings: BotSettings) => invoke<void>("discord_set_commands", { settings }),
  /** Lets the bot be added to your account; returns the link that adds it. */
  discordUserInstall: () => invoke<string>("discord_user_install"),
  discordRescanChannel: (channelId: string) => invoke<void>("discord_rescan_channel", { channelId }),
  discordDownloadSkipped: () => invoke<number>("discord_download_skipped"),
  discordSetBackupEnabled: (enabled: boolean) => invoke<void>("discord_set_backup_enabled", { enabled }),
  discordSetBackupInterval: (days: number) => invoke<void>("discord_set_backup_interval", { days }),
  discordBackupNow: () => invoke<BackupStatus>("discord_backup_now"),
  discordListBackups: () => invoke<BackupEntry[]>("discord_list_backups"),
  discordRestoreBackup: (messageId: string) => invoke<number>("discord_restore_backup", { messageId }),
  discordRefetchMissing: () => invoke<number>("discord_refetch_missing"),
  copyDiscordLinks: (ids: number[]) =>
    invoke<{ copied: number; uploading: number; missing: number }>("copy_discord_links", { ids }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  markUsed: (ids: number[]) => invoke<void>("mark_used", { ids }),
  duplicateGroups: () => invoke<number[][]>("duplicate_groups"),
  markNotDuplicates: (ids: number[]) => invoke<void>("mark_not_duplicates", { ids }),
  /** Keep one meme; the others give it their folders, tags and Discord copy, then are deleted. */
  mergeDuplicates: (keep: number, others: number[]) => invoke<void>("merge_duplicates", { keep, others }),
  pickerShow: () => invoke<void>("picker_show"),
  pickerHide: () => invoke<void>("picker_hide"),
  /** The picker's page has its memes: a window made on the shortcut can be shown. */
  pickerReady: () => invoke<void>("picker_ready"),
  pickerSettings: () => invoke<{ hotkey: string; autopaste: boolean }>("picker_settings"),
  pickerSetHotkey: (hotkey: string) => invoke<string>("picker_set_hotkey", { hotkey }),
  pickerSetAutopaste: (on: boolean) => invoke<void>("picker_set_autopaste", { on }),
  pickerRecent: () => invoke<ItemSummary[]>("picker_recent"),
  /** Copy a meme from the picker ("link": its Discord link, or the file if it has none; "gif": a video as a GIF). */
  pickerPick: (id: number, mode: "link" | "file" | "picture" | "gif") => invoke<"link" | "file" | "mp4" | "picture" | "text">("picker_pick", { id, mode }),
  pickerTarget: () => invoke<PickerTarget>("picker_target"),
  /** GIFs used lately and favorites (kept by the app, so this works offline). */
  gifHome: () => invoke<{ recent: Gif[]; favorites: Gif[] }>("gif_home"),
  gifTrending: () => invoke<Gif[]>("gif_trending"),
  gifSearch: (query: string) => invoke<Gif[]>("gif_search", { query }),
  gifFavorite: (id: string, on: boolean) => invoke<void>("gif_favorite", { id, on }),
  gifPick: (id: string, mode: "link" | "file" | "picture") => invoke<"link" | "file" | "mp4" | "picture">("gif_pick", { id, mode }),
  /** Copy a GIF or video meme as the file WhatsApp takes as a GIF (it makes a still of a .gif). */
  copyGifMp4: (id: number) => invoke<void>("copy_gif_mp4", { id }),
  revealItem: (id: number) => invoke<void>("reveal_item", { id }),
  /** Tags on any of these memes, with how many of them have each. */
  tagsFor: (ids: number[]) => invoke<[string, number][]>("tags_for", { ids }),
  /** Grab the video frame at `atMs` and copy it as a picture. */
  copyVideoFrame: (id: number, atMs: number) => invoke<void>("copy_video_frame", { id, atMs }),
  watchList: () => invoke<WatchFolder[]>("watch_list"),
  watchAdd: (path: string, folderId: number | null) => invoke<WatchFolder[]>("watch_add", { path, folderId }),
  watchRemove: (path: string) => invoke<WatchFolder[]>("watch_remove", { path }),
  appVersion: () => invoke<string>("app_version"),
  visionStatus: () => invoke<VisionStatus>("vision_status"),
  /** Switch picture search on (downloads the model the first time). */
  visionEnable: () => invoke<VisionStatus>("vision_enable"),
  /** Switch it off and delete the model. */
  visionDisable: () => invoke<VisionStatus>("vision_disable"),
  /** Start with Windows (hidden in the tray). */
  autostartGet: () => invoke<boolean>("autostart_get"),
  autostartSet: (on: boolean) => invoke<boolean>("autostart_set", { on }),
  /** Something unsaved is open: the hidden window must not be freed. */
  mainBusy: (busy: boolean) => invoke<void>("main_busy", { busy }),
  openLibraryFolder: () => invoke<void>("open_library_folder"),
  openItem: (id: number) => invoke<void>("open_item", { id }),
};

const srcCache = new Map<string, string>();
/** Turn an absolute library path into a URL the webview can load. */
export function fileSrc(path: string | null | undefined): string | undefined {
  if (!path) return undefined;
  let s = srcCache.get(path);
  if (!s) {
    s = convertFileSrc(path);
    srcCache.set(path, s);
  }
  return s;
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}

export function formatDuration(ms: number | null): string {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

export function displayName(i: { title: string; source_name: string; kind: Kind; text_preview?: string }): string {
  return i.title || i.source_name || (i.kind === "text" ? (i.text_preview ?? "").slice(0, 40) : "") || "Untitled";
}
