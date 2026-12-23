// Dev-only harness: open http://localhost:1420/mock/ in a normal browser to work on the UI
// without the Rust backend. Not part of the production build.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { playLength } from "../src/lib/speedCurve";

type Item = {
  id: number; kind: string; ext: string; width: number | null; height: number | null; duration_ms: number | null;
  title: string; source_name: string; favorite: boolean; media_path: string | null; thumb_path: string | null;
  text_preview: string; on_discord: boolean; template?: boolean; tags: { name: string; source: string }[]; folders: number[];
  ocr_text: string | null; note: string; text_body: string; size: number; pinned: boolean;
};

const A = "/mock/assets/";
let folders: { id: number; parent_id: number | null; name: string; count: number }[] = [
  { id: 1, parent_id: null, name: "reactions", count: 3 },
  { id: 2, parent_id: null, name: "gaming", count: 1 },
  { id: 3, parent_id: 2, name: "minecraft", count: 1 },
  { id: 4, parent_id: null, name: "Discord", count: 0 },
  { id: 5, parent_id: 4, name: "#memes", count: 0 },
  { id: 6, parent_id: 4, name: "#cars", count: 0 },
];
let folderSeq = 10;
let pickerHotkey = "Ctrl+Shift+Space";
let pickerAutopaste = true;
const usedAt = new Map<number, number>([[4, 2], [2, 1]]);
/** Find GIFs. `?target=chat|discord|other` is the app the picker came from; searching "offline" fails. */
const gifTarget = new URLSearchParams(location.search).get("target") ?? "unknown";
const mockGif = (id: string) => ({
  id, title: id.replace(/-/g, " "), url: `https://klipy.com/gifs/${id}`, mp4: "/mock/assets/test-clip.mp4", gif: "/mock/assets/spinning.gif",
  webp: "/mock/assets/spinning.gif", width: 220, height: 160, favorite: false, mp4_path: null, webp_path: null,
});
let gifFavs = ["sad-cat", "happy-dog", "cat-typing", "mind-blown", "ok-hand", "slow-clap", "facepalm"].map((id) => ({ ...mockGif(id), favorite: true }));
let gifRecent = ["cat-typing", "good-night", "lets-go"];
const gifSeen = new Map<string, ReturnType<typeof mockGif>>();
const gifList = (ids: string[]) =>
  ids.map((id) => {
    const g = { ...(gifSeen.get(id) ?? mockGif(id)), favorite: gifFavs.some((f) => f.id === id) };
    gifSeen.set(id, g);
    return g;
  });
const later = <T>(v: () => T, ms: number) => new Promise<T>((res, rej) => setTimeout(() => { try { res(v()); } catch (e) { rej(e); } }, ms));
let notDuplicates: string[] = [];
let discordMb = 10;
let botSettings = { on: true, everyone: false, inbox_channel_id: null as string | null };
let botAdded = false;
/** "Not on Discord" › Upload now was pressed. */
let uploadsStarted = false;
let watches: { path: string; folder_id: number | null; since: number }[] = [{ path: "C:\\Users\\me\\Downloads", folder_id: 1, since: Date.now() }];
/** Mock "close matches": `C0DE` stands for the OCR-misread `code`. */
const fold = (s: string) => s.toLowerCase().replace(/0/g, "o").replace(/[1l|]/g, "i");
let items: Item[] = [
  mk(1, "image", "code-compiles.png", 1, ["programming"], "WHEN THE CODE\nCOMPILES FIRST TRY", ["code", "compiles", "first", "try"]),
  mk(2, "image", "monday.png", 1, [], "ME ON MONDAY\nMORNING", ["monday", "morning"]),
  mk(3, "gif", "spinning.gif", 1, ["reaction"], "", []),
  mk(4, "image", "lag.png", 2, ["gaming"], "ONE MORE GAME\nSAID NO ONE EVER", ["game", "said", "one", "ever"]),
  mk(5, "image", "creeper.png", 3, [], "AW MAN\nSSSSS", ["man"]),
  mk(6, "video", "test-clip.mp4", null, [], "", []),
  {
    ...mk(7, "text", "", 1, ["copypasta"], null, []),
    title: "Navy seal",
    text_body: "What the heck did you just say about me, you little meme? I'll have you know I graduated top of my class.",
  },
];
// Two sounds; one pinned, with the code meme, to the top of the quick picker.
items.push(
  { ...mk(8, "audio", "vine-boom.mp3", 2, ["boom"], null, []), width: null, height: null, duration_ms: 1600, thumb_path: A + "vine-boom.jpg", size: 10_028, on_discord: true },
  { ...mk(9, "audio", "bruh.mp3", null, [], null, []), width: null, height: null, duration_ms: 900, thumb_path: A + "bruh.jpg", size: 5_868 },
);
/** Picture search (Settings › Picture search): off until switched on, like a new install. */
const vision = { available: true, installed: false, on: false, downloading: null as number | null, error: null as string | null, known: 0, total: 0, size_mb: 154 };
function learnPictures() {
  vision.total = items.filter((i) => i.kind !== "text" && i.kind !== "audio").length;
  const step = () => {
    if (!vision.on || vision.known >= vision.total) return;
    vision.known = Math.min(vision.total, vision.known + 2);
    emit("vision-changed", { ...vision });
    setTimeout(step, 300);
  };
  setTimeout(step, 300);
}
/** Templates, newest first, and the layouts the meme maker kept for them. */
let templates: number[] = [];
const templateLayouts = new Map<number, string>();
/** Pinned memes, in the order they were pinned. */
let pins: number[] = [8, 1];
items.forEach((it) => (it.pinned = pins.includes(it.id)));
items[0].favorite = true;
items[0].folders.push(5); // one meme in two folders
items[3].on_discord = true;
items[5].duration_ms = 4000;
items[5].size = 23 * 1048576; // over Discord's 10 MB: offers "Copy for Discord"
items[5].thumb_path = A + "test-clip.jpg";
for (const it of items) it.text_preview = it.text_body.slice(0, 280);

function mk(id: number, kind: string, file: string, folder: number | null, manual: string[], ocr: string | null, auto: string[]): Item {
  return {
    id, kind, ext: file.split(".").pop() ?? "", width: kind === "text" ? null : 800, height: kind === "text" ? null : 600,
    duration_ms: null, title: "", source_name: file, favorite: false,
    media_path: file ? A + file : null, thumb_path: kind === "image" || kind === "gif" ? A + file : null,
    text_preview: "", on_discord: false, folders: folder == null ? [] : [folder], ocr_text: ocr, note: "", text_body: "",
    size: kind === "text" ? 0 : 120_000,
    pinned: false,
    tags: [...manual, ...auto].map((name) => ({ name, source: "manual" })),
  };
}

// `/mock/?big`: a full library, to judge the layout with.
if (location.search.includes("big")) {
  ["AI art", "Cats", "Cooking", "Profile pics", "Reply images", "Screenshots", "Soundalikes", "Sponge", "Travel"].forEach((name, i) => folders.push({ id: 20 + i, parent_id: null, name, count: 0 }));
  folders.sort((a, b) => a.name.localeCompare(b.name));
  const tagNames = "dc sponge insomnia slander op dubai anime chess speed valorant pirates ohio cat dog work school food gym cars music news retro tiktok wholesome cursed deep-fried reaction finance history space".split(" ");
  const files: [string, string][] = [["image", "code-compiles.png"], ["image", "monday.png"], ["gif", "spinning.gif"], ["image", "lag.png"], ["image", "creeper.png"]];
  for (let i = 0; i < 90; i++) {
    const [kind, file] = files[i % files.length];
    const tags = i % 3 ? [] : tagNames.filter((_, j) => (i * 7 + j * 5) % (j + 4) === 0).slice(0, 6);
    items.push({ ...mk(100 + i, kind, file, i % 11 ? 20 + (i % 9) : null, tags, "", []), on_discord: i % 5 > 0 });
  }
}

/** Trashed memes: id → when. */
const trashed = new Map<number, number>();
const useCount = new Map<number, number>();
const live = () => items.filter((i) => !trashed.has(i.id));

function matches(it: Item, q: string): boolean {
  if (trashed.has(it.id) !== /(^|\s)is:trash\b/.test(q)) return false;
  return q.split(/\s+/).filter(Boolean).every((t) => {
    if (t === "is:trash") return true;
    if (t.startsWith("tag:")) return it.tags.some((x) => x.name === t.slice(4));
    if (t.startsWith("type:")) return it.kind === (t.slice(5) === "sound" ? "audio" : t.slice(5));
    if (t === "is:fav") return it.favorite;
    if (t === "is:pinned") return it.pinned;
    if (t === "is:template") return !!it.template;
    if (t === "is:recent") return usedAt.has(it.id);
    if (t === "is:untagged") return it.tags.length === 0;
    if (t === "is:nodiscord") return it.kind !== "text" && !it.on_discord;
    if (t === "folder:none") return it.folders.length === 0;
    const hay = [it.title, it.source_name, it.text_body, it.ocr_text ?? "", ...it.tags.map((x) => x.name)].join(" ").toLowerCase();
    return hay.includes(t.toLowerCase());
  });
}

function descendants(id: number): number[] {
  return [id, ...folders.filter((f) => f.parent_id === id).flatMap((f) => descendants(f.id))];
}

function memberships(ids: number[]): [number, number][] {
  return items.filter((i) => ids.includes(i.id)).flatMap((i) => i.folders.map((f) => [i.id, f] as [number, number]));
}

function pathOf(id: number): string {
  const f = folders.find((x) => x.id === id);
  if (!f) return "";
  return f.parent_id == null ? f.name : `${pathOf(f.parent_id)} › ${f.name}`;
}

function tagCounts() {
  const m = new Map<string, number>();
  for (const it of live()) for (const t of it.tags) m.set(t.name, (m.get(t.name) ?? 0) + 1);
  return [...m].map(([name, count], i) => ({ id: i + 1, name, count })).sort((a, b) => b.count - a.count);
}

mockWindows("main");
mockIPC(
  async (cmd, args: any) => {
    switch (cmd) {
      case "library_info":
        return {
          root: "C:\\mock",
          ffmpeg: true,
          stats: {
            items: live().length, images: live().filter((i) => i.kind === "image").length, gifs: live().filter((i) => i.kind === "gif").length,
            videos: live().filter((i) => i.kind === "video").length, texts: live().filter((i) => i.kind === "text").length,
            sounds: live().filter((i) => i.kind === "audio").length, pinned: live().filter((i) => i.pinned).length, templates: live().filter((i) => i.template).length,
            favorites: live().filter((i) => i.favorite).length,
            untagged: live().filter((i) => !i.tags.length).length, unfiled: live().filter((i) => !i.folders.length).length, on_discord: live().filter((i) => i.on_discord).length,
            not_on_discord: live().filter((i) => i.kind !== "text" && !i.on_discord).length, bytes: 1_234_567,
            trashed: trashed.size,
          },
        };
      case "search": {
        const r = args.req;
        let list = items.filter((i) => matches(i, r.query));
        if (/is:recent/.test(r.query)) list.sort((a, b) => (usedAt.get(b.id) ?? 0) - (usedAt.get(a.id) ?? 0));
        if (/is:pinned/.test(r.query)) list.sort((a, b) => pins.indexOf(a.id) - pins.indexOf(b.id));
        if (/is:template/.test(r.query)) list.sort((a, b) => templates.indexOf(a.id) - templates.indexOf(b.id));
        if (r.folder_id != null) {
          const ok = descendants(r.folder_id);
          list = list.filter((i) => i.folders.some((f) => ok.includes(f)));
        }
        let fuzzy = false;
        if (!list.length && r.query.trim()) {
          const words = r.query.split(/\s+/).filter((w: string) => w.length >= 4 && !w.includes(":"));
          if (words.length) {
            list = items.filter((i) => words.every((w: string) => fold([i.title, i.source_name, i.text_body, i.ocr_text ?? ""].join(" ")).includes(fold(w).slice(0, -1))));
            fuzzy = list.length > 0;
          }
        }
        if (/is:trash/.test(r.query)) list.sort((a, b) => trashed.get(b.id)! - trashed.get(a.id)!);
        if (r.sort === "most_used") list.sort((a, b) => (useCount.get(b.id) ?? 0) - (useCount.get(a.id) ?? 0));
        if (r.sort === "random") list = [...list].sort((a, b) => ((a.id * 7919 + (r.seed ?? 0)) % 101) - ((b.id * 7919 + (r.seed ?? 0)) % 101));
        // Picture search in the mock: "what it shows" is the file's name, and memes of the
        // same kind "look alike".
        const shows = (w: string) => items.filter((i) => i.kind !== "text" && i.kind !== "audio" && !trashed.has(i.id) && i.source_name.toLowerCase().includes(w));
        const plain = r.query.split(/\s+/).filter((w: string) => w && !w.includes(":") && !w.startsWith("-")).map((w: string) => w.toLowerCase());
        const ready = vision.on && vision.installed;
        if (r.like != null && ready) {
          const src = items.find((i) => i.id === r.like);
          list = items.filter((i) => i.id !== r.like && i.kind === src?.kind && !trashed.has(i.id));
          return { items: list.slice(r.offset, r.offset + r.limit), total: list.length, fuzzy: false, look: true };
        }
        if (ready && plain.length && (r.look || (!list.length && !fuzzy))) {
          const seen = plain.flatMap((w: string) => shows(w.slice(0, 3)));
          const found = [...new Set(seen)];
          if (r.look || found.length) return { items: found.slice(r.offset, r.offset + r.limit), total: found.length, fuzzy: false, look: true };
        }
        return { items: list.slice(r.offset, r.offset + r.limit), total: list.length, fuzzy, look: false };
      }
      case "vision_status":
        return { ...vision };
      case "vision_enable": {
        vision.on = true;
        vision.error = null;
        if (!vision.installed) {
          vision.downloading = 0;
          const step = () => {
            if (!vision.on) return;
            vision.downloading = Math.min(1, (vision.downloading ?? 0) + 0.2);
            if (vision.downloading >= 1) {
              vision.downloading = null;
              vision.installed = true;
              learnPictures();
            } else setTimeout(step, 350);
            emit("vision-changed", { ...vision });
          };
          setTimeout(step, 350);
        } else learnPictures();
        return { ...vision };
      }
      case "vision_disable":
        Object.assign(vision, { on: false, installed: false, downloading: null, error: null });
        emit("vision-changed", { ...vision });
        return { ...vision };
      case "get_item": {
        const it = items.find((i) => i.id === args.id)!;
        return {
          ...it, hash: "ab".repeat(32), template: !!it.template, template_layout: templateLayouts.get(it.id) ?? null,
          folders: it.folders.map((id) => ({ id, name: folders.find((f) => f.id === id)?.name ?? "", path: pathOf(id) })),
          created_at: Date.now() - 86_400_000 * 30,
          added_at: Date.now(),
          // Every seventh meme is a big video whose Discord copy is a smaller one.
          discord: it.on_discord
            ? [{ id: 1, guild_id: "1", channel_id: "2", message_id: "3", attachment_id: "4", filename: it.source_name, cdn_url: "", url_expires_at: null, origin: it.id % 7 === 0 ? "uploaded" : "imported", posted_at: Date.now() - 86_400_000 * 90, size: 9_800_000, shrunk: it.id % 7 === 0 }]
            : [],
          upload_state: it.on_discord || it.kind === "text" ? null : uploadsStarted ? "queued" : it.id % 2 ? "failed" : null,
          upload_error: it.on_discord || it.kind === "text" || uploadsStarted || !(it.id % 2) ? null : "too big for Discord (61.4 MB, the limit is 50 MB) and a smaller copy couldn't be made: the video is too long to fit in 50 MB",
        };
      }
      case "set_favorite":
        for (const it of items) if (args.ids.includes(it.id)) it.favorite = args.favorite;
        return null;
      case "template_set": {
        const it = items.find((i) => i.id === args.id)!;
        templates = templates.filter((id) => id !== args.id);
        if (args.on) {
          templates.unshift(args.id);
          if (args.layout) templateLayouts.set(args.id, args.layout);
        } else templateLayouts.delete(args.id);
        it.template = args.on;
        return null;
      }
      case "template_popular":
        if (new URLSearchParams(location.search).has("offline")) throw "the template list isn't answering: check your connection";
        return later(() => ["Drake", "Two Buttons", "Distracted Boyfriend", "Change My Mind"].map((name, i) => ({ id: `p${i}`, name, url: A + ["monday.png", "lag.png", "creeper.png", "code-compiles.png"][i], width: 800, height: 600 })), 400);
      case "template_add": {
        const id = Math.max(...items.map((i) => i.id)) + 1;
        items.push({ ...mk(id, "image", args.url.split("/").pop(), null, [], null, []), source_name: `${args.name} (template).png`, template: true });
        templates.unshift(id);
        return later(() => id, 500);
      }
      case "set_pinned":
        pins = pins.filter((id) => args.pinned || !args.ids.includes(id));
        if (args.pinned) pins.push(...args.ids.filter((id: number) => !pins.includes(id)));
        for (const it of items) it.pinned = pins.includes(it.id);
        return null;
      case "save_sound": {
        const src = items.find((i) => i.id === args.id)!;
        if (src.kind !== "video") throw "only videos have a sound to save";
        await new Promise((r) => setTimeout(r, 500));
        const id = Math.max(...items.map((i) => i.id)) + 1;
        items.push({
          ...src, id, kind: "audio", ext: "mp3", source_name: src.source_name.replace(/\.\w+$/, "") + " (sound).mp3", width: null, height: null,
          media_path: A + "vine-boom.mp3", thumb_path: A + "vine-boom.jpg", size: 10_028, on_discord: false, pinned: false, favorite: false,
          folders: [...src.folders], tags: src.tags.map((t) => ({ ...t })),
        });
        return id;
      }
      case "add_tags":
        for (const it of items)
          if (args.ids.includes(it.id))
            for (const t of args.tags) if (!it.tags.some((x) => x.name === t.toLowerCase())) it.tags.push({ name: t.toLowerCase(), source: "manual" });
        return null;
      case "remove_tags":
        for (const it of items) if (args.ids.includes(it.id)) it.tags = it.tags.filter((t) => !args.tags.includes(t.name));
        return null;
      case "move_items": {
        const out = args.fromFolderId == null ? null : descendants(args.fromFolderId);
        for (const it of items)
          if (args.ids.includes(it.id)) {
            it.folders = out == null ? [] : it.folders.filter((f) => !out.includes(f));
            if (args.folderId != null && !it.folders.includes(args.folderId)) it.folders.push(args.folderId);
          }
        return null;
      }
      case "add_to_folders":
        for (const it of items)
          if (args.ids.includes(it.id)) for (const f of args.folderIds) if (!it.folders.includes(f)) it.folders.push(f);
        return null;
      case "remove_from_folders":
        for (const it of items) if (args.ids.includes(it.id)) it.folders = it.folders.filter((f) => !args.folderIds.includes(f));
        return null;
      case "item_memberships":
        return memberships(args.ids);
      case "set_memberships":
        for (const it of items)
          if (args.ids.includes(it.id)) it.folders = args.pairs.filter((p: number[]) => p[0] === it.id).map((p: number[]) => p[1]);
        return null;
      case "folder_counts_for": {
        const m = new Map<number, number>();
        for (const [, f] of memberships(args.ids)) m.set(f, (m.get(f) ?? 0) + 1);
        return [...m];
      }
      case "create_folder": {
        const id = ++folderSeq;
        folders.push({ id, parent_id: args.parentId, name: args.name, count: 0 });
        return id;
      }
      case "rename_folder":
        folders.find((f) => f.id === args.id)!.name = args.name;
        return null;
      case "move_folder":
        if (descendants(args.id).includes(args.parentId)) throw "A folder can't go inside itself";
        folders.find((f) => f.id === args.id)!.parent_id = args.parentId;
        return null;
      case "delete_folder": {
        const f = folders.find((x) => x.id === args.id)!;
        for (const it of items)
          if (it.folders.includes(f.id)) {
            it.folders = it.folders.filter((x) => x !== f.id);
            if (f.parent_id != null && !it.folders.includes(f.parent_id)) it.folders.push(f.parent_id);
          }
        for (const k of folders) if (k.parent_id === f.id) k.parent_id = f.parent_id;
        folders = folders.filter((x) => x.id !== f.id);
        return null;
      }
      case "delete_items":
        items = items.filter((i) => !args.ids.includes(i.id));
        for (const id of args.ids) trashed.delete(id);
        return args.ids.length;
      case "trash_items":
        for (const id of args.ids) trashed.set(id, Date.now());
        return args.ids.length;
      case "restore_items":
        for (const id of args.ids) trashed.delete(id);
        return args.ids.length;
      case "empty_trash": {
        const n = trashed.size;
        items = items.filter((i) => !trashed.has(i.id));
        trashed.clear();
        return n;
      }
      case "list_folders":
        return folders.map((f) => ({ ...f, count: live().filter((i) => i.folders.includes(f.id)).length }));
      case "list_tags":
        return tagCounts();
      case "list_saved_searches":
        return [{ id: 1, name: "Programming", query: "tag:programming" }];
      case "job_stats":
        return [{ kind: "ocr", queued: 3, running: 1, failed: 0 }, { kind: "download", queued: 0, running: 0, failed: 2 }];
      case "failed_jobs":
        return [
          { id: 9, kind: "download", item_id: null, attempts: 8, last_error: "HTTP 500 from cdn.discordapp.com", payload: {} },
          { id: 10, kind: "download", item_id: null, attempts: 8, last_error: "timed out", payload: {} },
        ];
      case "discord_status":
        return {
          connected: true, has_token: true, bot: { id: "123", username: "MemeVault", bot: true },
          invite_url: "https://discord.com/oauth2/authorize?client_id=123&scope=bot&permissions=101376",
          settings: { guild_id: "g1", guild_name: "The Meme Server", vault_channel_id: "c9", auto_upload: true, folder_root: "Discord", max_download_mb: 0, keep_watching: false, threads: true, shrink_big: true },
          channels: [
            { channel_id: "c1", guild_id: "g1", name: "memes", oldest_seen_id: "1", newest_seen_id: "9", backfill_done: true, watch: true, found: 1840, downloaded: 1838 },
            { channel_id: "c2", guild_id: "g1", name: "shitposting", oldest_seen_id: "5", newest_seen_id: "9", backfill_done: false, watch: true, found: 412, downloaded: 380 },
          ],
          sync: { running: true, phase: "Importing history", channel: "#shitposting", messages_scanned: 2300, queued: 32, last_error: null, last_sync_at: null },
          upload_limit: 50 * 1048576,
          backup: { enabled: true, interval_days: 7, last_at: Date.now() - 3 * 3600_000, last_size: 2_400_000, last_error: null, pending_changes: 41 },
          skipped: [3, 180 * 1048576],
          commands: { state: botSettings.on ? "listening" : "off", error: null, user_install: botAdded, install_url: "https://discord.com/oauth2/authorize?client_id=123&integration_type=1&scope=applications.commands", instant_inbox: true, settings: { ...botSettings } },
        };
      case "discord_upload_missing": {
        uploadsStarted = true;
        const waiting = live().filter((i) => i.kind !== "text" && !i.on_discord);
        // Like the real uploads: they land one after another.
        waiting.forEach((it, n) => setTimeout(() => { it.on_discord = true; emit("item-updated", { id: it.id, summary: it }); }, 1500 * (n + 1)));
        return waiting.length;
      }
      case "discord_set_commands":
        botSettings = { ...args.settings };
        return null;
      case "discord_user_install":
        botAdded = true;
        return "https://discord.com/oauth2/authorize?client_id=123&integration_type=1&scope=applications.commands";
      case "discord_list_backups":
        return [
          { message_id: "b2", filename: "meme-store-backup-2026-12-06_0400.db.gz", size: 2_400_000, created_at: Date.now() - 3 * 3600_000 },
          { message_id: "b1", filename: "meme-store-backup-2026-12-05_0400.db.gz", size: 2_300_000, created_at: Date.now() - 27 * 3600_000 },
        ];
      case "discord_guilds":
        return [{ id: "g1", name: "The Meme Server", premium_tier: 2 }];
      case "discord_channels":
        return [
          { id: "c1", type: 0, name: "memes", parent_id: null, position: 0 },
          { id: "c2", type: 0, name: "shitposting", parent_id: null, position: 1 },
          { id: "c3", type: 0, name: "general", parent_id: null, position: 2 },
          { id: "c9", type: 0, name: "meme-vault", parent_id: null, position: 3 },
          { id: "c10", type: 15, name: "templates", parent_id: null, position: 4 },
        ];
      case "picker_settings":
        return { hotkey: pickerHotkey, autopaste: pickerAutopaste };
      case "picker_set_hotkey":
        if (/Space$/.test(args.hotkey) && args.hotkey === "Ctrl+Space") throw "can't use Ctrl+Space: another app may already use it";
        return (pickerHotkey = args.hotkey);
      case "picker_set_autopaste":
        pickerAutopaste = args.on;
        return null;
      case "picker_recent":
        return [...usedAt.entries()].sort((a, b) => b[1] - a[1]).map(([id]) => items.find((i) => i.id === id)).filter(Boolean);
      case "mark_used":
        for (const id of args.ids) {
          usedAt.set(id, Date.now());
          useCount.set(id, (useCount.get(id) ?? 0) + 1);
        }
        return null;
      case "duplicate_groups": {
        // The two "monday"-style pictures pretend to be the same meme.
        const g = [1, 2].filter((id) => live().some((i) => i.id === id));
        return g.length === 2 && !notDuplicates.includes(g.join()) ? [g] : [];
      }
      case "mark_not_duplicates":
        notDuplicates.push([...args.ids].sort().join());
        return null;
      case "merge_duplicates":
        for (const id of args.others) trashed.set(id, Date.now());
        return null;
      case "picker_pick":
        usedAt.set(args.id, Date.now());
        console.info("mock: picked", args.id, args.mode);
        return later(() => args.mode, args.mode === "gif" ? 1200 : 0);
      case "picker_target":
        return gifTarget;
      case "gif_home":
        return { recent: gifList(gifRecent), favorites: gifFavs };
      case "gif_trending":
        return later(() => gifList(Array.from({ length: 23 }, (_, i) => `trending-${i + 1}`)), 500);
      case "gif_search": {
        const q = String(args.query);
        return later(() => {
          if (q === "offline") throw "GIF search isn't answering: check your connection";
          if (q === "zzz") return [];
          const slug = q.trim().replace(/\s+/g, "-");
          return gifList([...gifFavs.filter((g) => g.title.includes(q)).map((g) => g.id), ...Array.from({ length: 30 }, (_, i) => `${slug}-${i + 1}`)]);
        }, q.length < 3 ? 900 : 300);
      }
      case "gif_favorite":
        gifFavs = gifFavs.filter((g) => g.id !== args.id);
        if (args.on) gifFavs.unshift({ ...gifList([args.id])[0], favorite: true });
        return null;
      case "gif_pick":
        gifRecent = [args.id, ...gifRecent.filter((id) => id !== args.id)].slice(0, 5);
        console.info("mock: picked gif", args.id, args.mode);
        return later(() => args.mode, 400);
      case "copy_gif_mp4":
        usedAt.set(args.id, Date.now());
        return null;
      case "picker_show":
      case "picker_ready":
      case "main_show":
      case "picker_hide":
        return null;
      case "copy_discord_links":
        return { copied: args.ids.length, uploading: 0, missing: 0 };
      case "copy_files":
        return args.ids.length;
      case "import_links": {
        const n = (String(args.text).match(/https?:\/\/\S+|x\.com\/\S+/g) ?? []).length;
        if (!n) throw "no link found: paste a link like https://x.com/someone/status/123";
        // Like the real fetch job: the meme arrives a moment later.
        setTimeout(() => {
          const id = Math.max(...items.map((i) => i.id)) + 1;
          const it = { ...mk(id, "video", "test-clip.mp4", args.folderId ?? null, [], "", []), duration_ms: 4000, thumb_path: A + "test-clip.jpg", source_name: `x_link_${id}.mp4` };
          items.unshift(it);
          emit("library-changed", null);
          emit("link-imported", { url: String(args.text).trim(), ids: [id], added: 1 });
        }, 1200);
        return n;
      }
      case "paste_import":
        return { kind: "links", count: 1 };
      case "tags_for": {
        const m = new Map<string, number>();
        for (const it of items) if (args.ids.includes(it.id)) for (const t of it.tags) m.set(t.name, (m.get(t.name) ?? 0) + 1);
        return [...m].sort((a, b) => b[1] - a[1]);
      }
      case "copy_video_frame":
      case "copy_image":
      case "open_library_folder":
        return null;
      case "edit_source":
        return later(() => A + "test-clip.mp4", 600);
      case "video_strip":
        return A + "test-strip.jpg";
      case "edit_video": {
        const src = items.find((i) => i.id === args.id)!;
        for (let p = 0; p <= 1; p += 0.1) {
          await new Promise((r) => setTimeout(r, 120));
          emit("edit-progress", { id: args.id, progress: Math.min(1, p) });
        }
        const id = Math.max(...items.map((i) => i.id)) + 1;
        (window as any).lastEdit = args; // to look at from the console
        const points = (args.curve ?? []).map(([t, v]: [number, number]) => ({ t, v }));
        const parts = args.keep.map(([a, b]: [number, number], i: number) => ((args.fx?.holds?.[i] ?? 0) > 0 ? { a, b: a, hold: args.fx.holds[i] } : { a, b }));
        const joined = parts.reduce((s: number, c: { a: number; b: number; hold?: number }) => s + (c.hold ?? c.b - c.a), 0);
        const ms = (points.length ? playLength(parts, points) : joined / (args.speed ?? 1)) * (args.fx?.reverse === 2 ? 2 : 1);
        // A video saved as a GIF is a GIF; a GIF that got a sound is a video.
        const made = args.fx?.as_gif ? { kind: "gif" as const, ext: "gif" } : src.kind === "gif" && args.fx?.music ? { kind: "video" as const, ext: "mp4" } : { kind: src.kind, ext: src.ext };
        items.push({ ...src, ...made, id, source_name: src.source_name.replace(/\.\w+$/, "") + ` (edited).${made.ext}`, duration_ms: ms, folders: [...src.folders], tags: src.tags.map((t) => ({ ...t })), size: Math.round(src.size * 0.5) });
        if (args.replace) trashed.set(args.id, Date.now());
        return { id, replaced: args.replace };
      }
      case "add_text": {
        const src = items.find((i) => i.id === args.id)!;
        (window as any).lastOverlay = args; // to look at from the console
        for (let p = 0; p <= 1; p += 0.25) {
          await new Promise((r) => setTimeout(r, 120));
          emit("edit-progress", { id: args.id, progress: p });
        }
        const id = Math.max(...items.map((i) => i.id)) + 1;
        items.push({ ...src, id, source_name: src.source_name.replace(/\.\w+$/, "") + ` (meme).${src.ext}`, width: args.w, height: args.h + args.bar, on_discord: false, folders: [...src.folders], tags: src.tags.map((t) => ({ ...t })) });
        return id;
      }
      case "picture_with_sound": {
        const src = items.find((i) => i.id === args.id)!;
        const clip = items.find((i) => i.kind === "video")!;
        const tune = items.find((i) => i.id === args.sound)!;
        (window as any).lastPicture = args;
        await new Promise((r) => setTimeout(r, 600));
        const id = Math.max(...items.map((i) => i.id)) + 1;
        items.push({ ...clip, id, source_name: src.source_name.replace(/\.\w+$/, "") + " (with sound).mp4", duration_ms: tune.duration_ms, on_discord: false, folders: [...src.folders], tags: src.tags.map((t) => ({ ...t })) });
        return id;
      }
      case "add_picture": {
        const src = items.find((i) => i.id === args.id)!;
        (window as any).lastPicture = args; // to look at from the console
        const id = Math.max(...items.map((i) => i.id)) + 1;
        const url = `data:image/${args.ext === "png" ? "png" : "jpeg"};base64,${args.data}`;
        items.push({ ...src, id, ext: args.ext, source_name: src.source_name.replace(/\.\w+$/, "") + ` (edited).${args.ext}`, media_path: url, thumb_path: url, on_discord: false, folders: [...src.folders], tags: src.tags.map((t) => ({ ...t })) });
        if (args.replace) trashed.set(args.id, Date.now());
        return id;
      }
      case "copy_for_discord": {
        const it = items.find((i) => i.id === args.id)!;
        await new Promise((r) => setTimeout(r, 900));
        const limit = discordMb * 1048576;
        return it.size > limit
          ? { shrunk: true, size: Math.round(limit * 0.86), original: it.size, limit_mb: discordMb }
          : { shrunk: false, size: it.size, original: it.size, limit_mb: discordMb };
      }
      case "discord_copy_limit":
        return discordMb;
      case "set_discord_copy_limit":
        return (discordMb = Math.min(500, Math.max(1, args.mb)));
      case "autostart_get":
        return localStorage.getItem("mockAutostart") === "1";
      case "autostart_set":
        localStorage.setItem("mockAutostart", args.on ? "1" : "0");
        return args.on;
      case "main_busy":
        return null;
      case "app_version":
        return "0.1.13 (mock)";
      case "watch_list":
        return watches;
      case "watch_add":
        watches = [...watches.filter((w) => w.path !== args.path), { path: args.path, folder_id: args.folderId, since: Date.now() }];
        return watches;
      case "watch_remove":
        watches = watches.filter((w) => w.path !== args.path);
        return watches;
      case "import_status":
        return { running: false, total: 0, done: 0, added: 0, duplicates: 0, skipped: 0, current: "", errors: [] };
      default:
        console.debug("mock: unhandled", cmd, args);
        return null;
    }
  },
  { shouldMockEvents: true },
);
// Serve "library paths" straight from the dev server.
(window as any).__TAURI_INTERNALS__.convertFileSrc = (p: string) => p;

await import("../src/main");
