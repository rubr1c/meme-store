# Meme Store: notes for Claude

A Windows desktop app (Rust + Tauri 2, Svelte 5 UI) for the user's meme collection: images, GIFs, videos and text memes, with folders, tags, search, OCR, and a Discord server used as the online copy. `README.md` covers setup, search syntax, keys and layout. This file holds what the user decided and the rules for working on the project.

## What the user wants (their decisions)

- **The app is the main place for memes from now on.** The Discord server was where memes used to live. Its history is imported once, and after that Discord is only the online copy / database. The user's upload speed is bad, so links to existing Discord copies are preferred over re-uploading.
- **Tags are manual only.** Text read from images (OCR) is searched directly by the normal search box. The automatic OCR keyword tags were removed (migration 002) because they duplicated the text. Don't add automatic tags back.
- **Folders are the user's own.** The import puts memes into `Discord › #channel` folders, but the user moves them freely, keeps some channel folders and deletes others. Moving, renaming or deleting folders must never break the Discord link: links live on the item (`discord_refs.item_id`), never on folders. The sync never moves an item that is already in a folder.
- **A meme can be in many folders, stored once** (migration 003, table `item_folders`; `items.folder_id` is no longer used). "Move" takes it out of the folder being viewed (its whole subtree), or out of every folder when viewing All, then puts it in the target. "Add" only adds. Deleting a folder hands its memes to the parent folder (top-level: they become unfiled if in no other folder). Every folder change offers Undo (memberships snapshot + `set_memberships`).
- **UX the user asked for:** a short right-click menu (no long lists of folders in it) and easy moving between folders: the folder picker (`M` move, `A` add, type to search or create), dragging onto a sidebar folder (drop = move, Ctrl+drop = add; folders drag onto folders, or onto the "Folders" heading for top level), and a location bar with selection actions.
- **Discord setup:**
  - Every channel is ticked by default, with a "Select all" toggle.
  - Each channel's history is imported once. Checking for new posts is opt-in (`keep_watching`, off by default).
  - Memes added in the app upload in the background to the private **vault** channel (`#vault`).
  - The library database is **backed up automatically to the vault** (once per interval, **weekly by default**, user-editable 1 to 365 days in the Discord panel, setting `backup_interval_days`; only if something changed; no extra backups after bursts of changes, the user asked for weekly only; last 5 kept), with Restore in the Discord panel.
- **Big or failing downloads must not block the import.** Files over 25 MB use their own one-at-a-time lane (`download_big`). Failed jobs go to the back of the queue (claim order is `attempts, next_run_at`). The user can set "skip files bigger than N MB" and download the skipped ones later.
- English-only OCR. Bot built into the app (no separate server). Svelte + TS UI.
- **Memes from links and paste** (asked for 2026-12-07, main use: X / Twitter videos). *Link* button and `Ctrl+V` queue a `fetch` job (`crates/fetch`, payload `{url, folder_id, tags}`); the meme then uploads to the vault like any new one. X posts use X's embed endpoint (`cdn.syndication.twimg.com/tweet-result`, any token works), then `api.fxtwitter.com` (sees posts marked sensitive), then yt-dlp. Other sites (YouTube, Instagram, TikTok…) go through yt-dlp. The app keeps its own copy in `%APPDATA%\com.memestore.desktop\tools\yt-dlp.exe` (first copied from the user's `C:\tools\yt-dlp`, else downloaded from GitHub releases) and replaces it with the newest release at most every 20 h (`keep_ytdlp_current`). It reads the newest version from where github.com/yt-dlp/yt-dlp/releases/latest redirects, not from api.github.com, which fails on the user's line. An old yt-dlp is what broke YouTube before. Pages that only preview a picture fall back to `og:image` only when yt-dlp says "Unsupported URL", never for a failed video. Post text and the link go in the item's note. 500 MB cap.
- **Quick picker** (asked for 2026-12-10): global hotkey (default `Ctrl+Shift+Space`, setting `picker_hotkey`) opens a small always-on-top `picker` window (`src-tauri/src/picker.rs`, `ui/src/Picker.svelte`, same page as the app, chosen by window label or `?picker` in the mock). Enter = Discord link (falls back to the file after 3 s or if not on Discord), Shift+Enter = file; then it hides and pastes into the window that was in front (Win32 `SetForegroundWindow` + `SendInput` Ctrl+V; never into Meme Store itself), unless "Paste for me" (`picker_autopaste`) is off. Recent picks (`picker_recent`) show first. Closing the main window quits the app (the hidden picker window would otherwise keep it running).
- **The user wants a real installed app pinned to the taskbar,** not `tauri dev`. The first release was installed on 2026-12-06.
- **Every change, in this chat or any later one, ends with a rebuilt release installed on the user's PC** (steps below) and a commit pushed to GitHub.

## Release and migration rules (important)

- **After every change: bump the version, build, install, commit, push.**
  1. Bump the patch version in `src-tauri/tauri.conf.json`, `Cargo.toml` (`[workspace.package]`) and `package.json`, so the installed version shows which build it is.
  2. `cargo test --workspace`, `npm run check`, then `npm run tauri build` (run it in the background; it takes several minutes). The NSIS installer lands in `target/release/bundle/nsis/`.
  3. Install it with the updater: `explorer.exe C:\Users\aliza\Programming\meme-store\update.cmd`. It must go through Explorer (see the sandbox note below). `scripts/update.ps1` closes the app, copies `library.db` to `%APPDATA%\com.memestore.desktop\backups-before-update\<time>\` (last 10 kept), runs the installer with `/S`, and starts the app again. It logs to `%APPDATA%\com.memestore.desktop\update.log`; read that log to confirm it worked. The user can also double-click `update.cmd`.
  4. Commit and push to `origin main` (https://github.com/rubr1c/meme-store). Commit regularly during work too, not only at the end. Never commit secrets (the bot token is in the Windows Credential Manager, not in files).
- Dev and release use the **same data folder**: `%APPDATA%\com.memestore.desktop\library` (`library.db`, `media/`, `thumbs/`). They share the identifier `com.memestore.desktop`, so switching between them needs no data move. Don't change the identifier.
- **Schema changes go in a new numbered migration only.** Add `crates/core/migrations/00N_*.sql` and append it to `MIGRATIONS` in `crates/core/src/db.rs`; it can take an optional Rust `after` step. Never edit or reorder a migration that has shipped. Migrations run at startup inside a transaction, and the version is stored in `PRAGMA user_version`. An app older than the library refuses to open it.
- Every migration needs a test in the style of `db::tests::migrates_v1_library`: build the old schema with realistic rows, migrate, and check the data.
- The app backs up the database by itself before running any migration, to `library/backups/before-schema-N-<time>.db`. The updater also copies it before every install. After installing a build with a migration, check the real DB's `PRAGMA user_version` with `node:sqlite` (read-only).
- The app must be closed before installing a release; the installer replaces the exe.

## Working on it

- Tests: `cargo test --workspace` (core, media, ocr incl. a real OCR pipeline test, Discord against wiremock). `npm run check` runs svelte-check. `npm run build` builds the UI.
- Run: `npm run tauri dev`. Port 1420 must be free; a leftover `vite` from a previous run blocks it.
- The UI without the backend: `npm run dev`, then open `http://localhost:1420/mock/` (mock data in `ui/mock/mock.ts`). Keep the mock in step when command results change. Computer-use can't drive the dev build window, so check UI changes in the browser mock.
- **Claude's tools run inside the Claude desktop app's package, so Windows redirects their AppData writes.** Anything they start writes `%APPDATA%` into `%LOCALAPPDATA%\Packages\Claude_pzs8sxrjxfjjc\LocalCache\Roaming\…` instead. That includes `npm run tauri dev` from the Bash tool. The app then silently opens an empty library there, and that copy shadows the real file for later shell reads.
  - To run the app on the user's real library, start Vite (`npm run dev`) and launch the exe through Explorer: `explorer.exe C:\Users\aliza\Programming\meme-store\target\debug\meme-store.exe`. Explorer starts it outside the package.
  - Only read the real DB (e.g. with Node's built-in `node:sqlite`). `python` here is the Microsoft Store build and has its own redirected view.
  - If a stray copy appears under the Claude package path above, delete it.
- When editing files with Python on Windows, use `PYTHONUTF8=1` and `encoding='utf-8'`. A cp1252 write once corrupted `…` and `—` in Svelte files.
- Never write `while let Some(x) = f(&lib.conn())…`: the MutexGuard lives for the whole loop body and deadlocks. Bind it with `let` first.

## Things learned about Discord

- **The CDN re-encodes many images on the fly** (`x-discord-transform-duration` header). The bytes served can be much bigger than the attachment `size`; for example, a 2.6 MB iPhone JPEG came back as 11 MB. So downloads are checked against `Content-Length`, never against `size`. The old strict check stalled the first import at about 165 files.
- Signed CDN links expire (`ex` hex param). `POST /attachments/refresh-urls` refreshes them. The app renews every saved meme link once a day in the background (`links_loop`, every 22 h, batches of 50 spaced 20 s apart, setting `discord_links_refreshed_at`), so "Copy link" copies the saved link instantly and only asks Discord when it has already expired. A 404 on an embed whose signature is still valid means the file is gone.
- No overall HTTP timeout on downloads/uploads, only a 60 s stall timeout. API calls have 120 s.
- **reqwest's `read_timeout` keeps running while a request body is being sent**, so it cut off every vault upload slower than 60 s ("error sending request", any video over ~5 MB on the user's line). Uploads use their own client without a read timeout (`upload_http`), guarded by the stall watchdog and a 3-minute wait for Discord's answer (`tests/slow_upload.rs`). The status bar shows upload progress (`upload-progress` events), and failed uploads are retried at every start.
- Some TikTok/phone videos tag their colour space as "reserved". ffmpeg frame grabs fall back to an `h264_metadata` / `hevc_metadata` bitstream filter.
- **Uploads must never post twice.** A dropped connection can lose Discord's answer after the file was stored. So every vault upload carries a `-# ms:<hash16>` tag and a `nonce` with `enforce_nonce`. Before posting, `find_uploaded` scans the latest vault messages for the tag (or the same name and size), adopts the oldest copy and deletes extra bot copies. Uploads use a progress watchdog (`UPLOAD_STALL`), because reqwest's read timeout doesn't cover sending the body. "Not connected" is `Failure::Wait`, which uses no attempts, and `sync_loop` reconnects every 30 s.
- The bot needs **Message Content Intent**. The user's server is "edit". Its vault channel is `#vault`.

## Ideas not built yet

Near-duplicate review (perceptual hashes are already stored), thread/forum import, re-encoding files over the upload limit, minimise to tray.
