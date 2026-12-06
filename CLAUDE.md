# Meme Store: notes for Claude

A Windows desktop app (Rust + Tauri 2, Svelte 5 UI) for the user's meme collection: images, GIFs, videos and text memes, with folders, tags, search, OCR, and a Discord server used as the online copy. `README.md` covers setup, search syntax, keys and layout. This file holds what the user decided and the rules for working on the project.

## What the user wants (their decisions)

- **The app is the main place for memes from now on.** The Discord server was where memes used to live. Its history is imported once, and after that Discord is only the online copy / database. The user's upload speed is bad, so links to existing Discord copies are preferred over re-uploading.
- **Tags are manual only.** Text read from images (OCR) is searched directly by the normal search box. The automatic OCR keyword tags were removed (migration 002) because they duplicated the text. Don't add automatic tags back.
- **Folders are the user's own.** The import puts memes into `Discord › #channel` folders, but the user moves them freely, keeps some channel folders and deletes others. Moving, renaming or deleting folders must never break the Discord link: links live on the item (`discord_refs.item_id`), never on folders. The sync never moves an item that is already in a folder.
- **Discord setup:**
  - Every channel is ticked by default, with a "Select all" toggle.
  - Each channel's history is imported once. Checking for new posts is opt-in (`keep_watching`, off by default).
  - Memes added in the app upload in the background to the private **vault** channel (`#vault`).
  - The library database is **backed up automatically to the vault** (daily and after bursts of changes, last 5 kept), with Restore in the Discord panel.
- **Big or failing downloads must not block the import.** Files over 25 MB use their own one-at-a-time lane (`download_big`). Failed jobs go to the back of the queue (claim order is `attempts, next_run_at`). The user can set "skip files bigger than N MB" and download the skipped ones later.
- English-only OCR. Bot built into the app (no separate server). Svelte + TS UI.
- **The user wants a real installed app pinned to the taskbar,** not `tauri dev`.

## Release and migration rules (important)

- **Don't build a release until the user says so.** The user is still making changes.
- **After the first release, every change gets a new release build:** `npm run tauri build`, then the NSIS installer in `target/release/bundle/nsis/`. Tell the user to run the installer; it upgrades in place.
- Dev and release use the **same data folder**: `%APPDATA%\com.memestore.desktop\library` (`library.db`, `media/`, `thumbs/`). They share the identifier `com.memestore.desktop`, so switching between them needs no data move. Don't change the identifier.
- **Schema changes go in a new numbered migration only.** Add `crates/core/migrations/00N_*.sql` and append it to `MIGRATIONS` in `crates/core/src/db.rs`; it can take an optional Rust `after` step. Never edit or reorder a migration that has shipped. Migrations run at startup inside a transaction, and the version is stored in `PRAGMA user_version`. An app older than the library refuses to open it.
- Every migration needs a test in the style of `db::tests::migrates_v1_library`: build the old schema with realistic rows, migrate, and check the data.
- Before the first launch of a build that adds a migration, copy the user's `library.db` (plus `-wal`/`-shm`) to `%APPDATA%\com.memestore.desktop\backups-before-migration\` as a safety net.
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
- Signed CDN links expire (`ex` hex param). `POST /attachments/refresh-urls` refreshes them. A 404 on an embed whose signature is still valid means the file is gone.
- No overall HTTP timeout on downloads/uploads, only a 60 s stall timeout. API calls have 120 s.
- Some TikTok/phone videos tag their colour space as "reserved". ffmpeg frame grabs fall back to an `h264_metadata` / `hevc_metadata` bitstream filter.
- The bot needs **Message Content Intent**. The user's server is "edit". Its vault channel is `#vault`.

## Ideas not built yet

Global hotkey quick-picker, near-duplicate review (perceptual hashes are already stored), thread/forum import, re-encoding files over the upload limit, minimise to tray.
