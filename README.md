# Meme Store

A fast desktop app for your memes (images, GIFs, videos, sounds and text) with tags, folders and search. It reads the text inside every meme (OCR), can find memes by what they show, has editors for pictures, videos and GIFs with a meme maker, and treats a Discord server as the online copy of your library.

Built with Rust and Tauri 2, with a Svelte UI, SQLite FTS5 search and Windows' built-in OCR.

## Run it

Requirements: Rust (MSVC toolchain), Node 22.12+ or 24+, and **ffmpeg on PATH**. ffmpeg is used for video thumbnails and for reading text in videos.

```powershell
npm install
npm run tauri dev       # development
npm run tauri build     # installer in target/release/bundle/nsis
```

To install or update the app from the newest build, run `update.cmd` (double-click it). It closes the app, copies `library.db` to `backups-before-update`, installs the new build silently over the old one and starts it again. A log goes to `%APPDATA%\com.memestore.desktop\update.log`. Every push to `main` with a new version number also builds the installer on GitHub and publishes it under *Releases* (`.github/workflows/release.yml`).

The library lives in `%APPDATA%\com.memestore.desktop\library` (shared by dev and release builds; the schema is upgraded automatically on start). It holds `library.db`, plus `media/` and `thumbs/`, where files are stored by content hash so duplicates are only stored once.

## Using it

- **Import**: drag files or folders onto the window, or use *Import files* / *Import folder*. Subfolders become library folders. `.txt` files become text memes.
- **Quick picker**: press `Ctrl+Shift+Space` in any app (or the lightning button in the top bar). Type to search, arrows to move, `Enter` pastes the meme's Discord link into the app you were in (the file if it isn't on Discord yet), `Shift+Enter` pastes the file itself, `Alt+Enter` pastes it as a picture, `Ctrl+Enter` pastes a video (1 minute at most) as a GIF without sound, text memes paste their text, sounds always paste as the sound file (`Ctrl+Space` plays the highlighted one first). `Tab` switches between All, Favorites, GIFs, Videos, Pictures, Text and Sounds; the highlighted meme plays in the preview on the right. **Pins**: `Ctrl+P` (or the pin on a tile) pins a meme so it always sits at the top of the picker, ahead of the recently used ones, in the order you pinned them; `Ctrl+P` again unpins it. In the main window it is `P`, *Pin in the picker* in the right-click menu, or the pin in the viewer, and the sidebar gets a *Pinned* view once something is pinned. Untick *Paste for me* to only copy. Click the shortcut in the picker's corner to change it. The memes you use most (and lately) come first. Works whenever Meme Store is running, also from the tray.
- **Find GIFs** (last tab of the quick picker): search GIFs on the web without an account or a key (it uses the search behind Discord's own GIF picker, so what you type on this tab goes to Discord). `Enter` pastes what the app you came from plays: an MP4 that WhatsApp and Telegram show as a moving GIF, a link in Discord, the `.gif` anywhere else. The star (or `Ctrl+F`) makes a GIF a favorite: favorites are listed first, work offline, and are kept apart from your memes (not in the library, never uploaded to Discord). Your own GIFs in the picker are pasted the same way; in the main window, right-click a GIF › *Copy for WhatsApp*, or a video › *Copy as a GIF for WhatsApp*.
- **Sounds**: MP3, M4A, OGG, Opus, WAV, FLAC and AAC files are memes too (the *Sounds* type above the grid, `type:sound` in search). A sound shows as its waveform with its name and length; the play button on the tile plays it without opening it, and the viewer has a player (`Space`, `[` and `]` for speed). Add them like any meme: drop the file, *Add memes*, a direct link to the file, or from Discord. *Save sound* in the viewer of a video saves that video's sound as a new MP3 meme with the video's folders and tags. Copying a sound gives the file under its own name (`vine boom.mp3`), since chat apps show a sound by its file name. Watch folders leave sound files alone (a Downloads folder also gets music), and when a Discord channel's history is imported, voice messages are skipped; *Save to Meme Store* on a voice message still saves it. ffmpeg draws the waveform.
- **Recently used**: every meme you copy (file, picture, Discord link, text) or pick in the quick picker shows up here, latest first.
- **Tray**: closing the window keeps Meme Store running in the tray (the picker hotkey, uploads and backups keep working). Click the tray icon or the pinned taskbar icon to open it again; right-click the tray icon to *Quit*. With nothing open, only the small background program is left running (about 25 MB): the main window is let go a minute after it is closed, the picker five minutes after it was last used, and the first press of the shortcut after that takes about half a second longer. *Settings › Start with Windows* starts Meme Store in the tray when you sign in.
- **Tidy up** (bottom of the sidebar; click it to unfold): *No tags* and *No folder* list memes still to sort (select all, then `M`/`A`/tag them). *Duplicates* shows memes that look like the same picture with the same text (reposts, re-saves, resized copies), one group at a time: *Keep this* keeps that copy and deletes the others, after moving their folders, tags and Discord copy over; *Not duplicates* stops showing that group. Keys: `1`–`9` keep, `S` skip, `Esc` close.
- **Links and paste**: *Add memes › From a link…* downloads memes from links: X / Twitter posts (every picture and video in the post, or just one with `…/video/2`), direct picture and video links, pages that preview one, and video sites such as YouTube, Instagram, TikTok or Reddit through [yt-dlp](https://github.com/yt-dlp/yt-dlp). The app keeps its own copy of yt-dlp in `%APPDATA%\com.memestore.desktop\tools` (copied from an installed one, or downloaded from yt-dlp's GitHub releases) and updates it once a day, since video sites change often. `Ctrl+V` in the app imports whatever you copied: files from Explorer, a link, or a picture; other text opens *New text*. Downloads run in the background, retry when the connection drops, keep the post text in the note (searchable), and upload to the vault like any new meme. To keep **only a part of a video**, fill in *from* and *to* in that dialog (`1:23`, `83` or `1m23s`; either may stay empty). Video sites then send just that part, so ten seconds of a two-hour video is a short download; a link that points at a moment (`?t=83`) fills in the start.
- **Search**: type words that appear anywhere: in the meme's text, tags, title or filename. Filters:
  `tag:cat` `tag:react*` `folder:gaming` (includes subfolders) `folder:none` `type:image|gif|video|text|sound` `is:fav` `is:pinned` `is:untagged` `is:local` `is:synced` `is:nodiscord` (has a file but no copy on Discord) `has:ocr`. Put `-` in front of any word or filter to exclude it, and use `"quotes"` for phrases. Save a search as a *smart folder* with the bookmark icon (it shows once you type). The box suggests filters, tag and folder names as you type (`Tab` completes) and lists your recent searches. When nothing matches exactly, it shows close matches (a letter or two off, which forgives the usual mistakes in text read from pictures) and says so above the grid. While a sidebar view such as *Images* is open, a chip in the box shows that the search is limited to it.
- **Picture search** (*Settings › Picture search*, off until you switch it on): finds memes by what they show, with nothing written on them: “cat on a skateboard”, “a man crying”, “spongebob”. It needs a one-time download of 155 MB (a picture model that runs on this PC; nothing is sent anywhere), then looks at every meme once in the background, and at new ones as they arrive. Type words and press *By look* above the grid to search by what the pictures show; when no meme has the words you typed, the memes that show them are listed by themselves (marked as such). *More like this* in the right-click menu lists the memes that look like one meme. The quick picker and `/meme` in Discord add picture matches after the word matches. Filters still work (`a cat type:video`). *Switch off* deletes the download.
- **Types**: the *All / Images / GIFs / Videos / Text* tabs above the grid narrow whatever you are viewing, inside a folder too.
- **Order**: memes you use most come first (never used: newest first). The menu above the grid also has *Newest*, *Oldest* (by the meme's own date: when it was posted on Discord, or added here), *Name* and *Largest*. Searches start with the best match; *Recently used*, *Pinned* and *Trash* keep their own order.
- **Layout**: the sliders button above the grid switches between squares and *whole memes* (rows where every meme keeps its shape) and sets their size; `Ctrl+scroll` changes the size too. *Random* order stays the same while you scroll; the shuffle button next to it reshuffles. When new memes arrive while you are scrolled down or have memes selected, the grid stays put and a *new memes* button appears at the top instead.
- **Viewer** (`Enter`): wheel or `+`/`-` zooms, drag to move around, double-click for actual size, `0` fits again. Videos: `Space` play/pause, `,` and `.` step one frame, `[` and `]` change the speed, *Copy frame* copies the current frame as a picture. `I` shows the text found in the meme, its tags and folders. Next/previous keeps going past the memes loaded so far.
- **Settings** (gear icon or `Ctrl+,`): quick picker shortcut, Start with Windows, the theme (19 of them, dark and light, one like Discord; the picker and the editors follow it), layout, picture search, watch folders, the library folder and the version. `?` lists every key.
- **Trash**: `Del` (or *Move to trash*) puts memes in the *Trash* (bottom of the sidebar) with Undo; they keep their folders, tags and Discord copy, so *Restore* brings everything back. In the Trash, `Del` / *Delete for good* removes them for good, *Empty trash* removes all of them, and anything left there goes by itself after 30 days. Adding the same file again takes it out of the trash. Duplicates you don't keep go to the trash too.
- **Tag mode** (`Shift+T`, or *Tag one by one* above the grid): goes through the memes shown (for example *No tags*) one at a time, big, with the tag box ready. Type a tag and `Enter`; `Enter` on an empty box goes to the next meme; `←`/`→` move. Chips offer your tags that appear in the meme's text, the tags you just used, and your most used tags; nothing is tagged without you clicking or typing it.
- **Copy for Discord**: Discord takes files up to 10 MB without Nitro (change it in Settings). For bigger memes the right-click menu and the viewer offer *Copy for Discord*, which makes a smaller copy that fits (videos re-encoded at the bitrate that fits, GIFs with fewer colors/frames, big pictures as JPEG) and copies that; the original stays as it is and the small copy is kept for next time. `Ctrl+C` on a too-big file offers it too.
- **Add text to GIFs and videos** (`C`, *Add text* in the viewer, or *Add text…* in the right-click menu): the meme maker. Pictures get their text in the picture editor (below; `C` on a picture opens it ready to type). A white or black caption bar above the meme, top and bottom text, and as many other texts as you like. Drag a text to move it, its corner to resize it, its side to change where lines break; pick a style (classic outline, clean, label), a colour and a size. Emoji and Arabic work. *Save and copy* (`Ctrl+Enter`) makes a new meme with the same folders and tags and copies it, ready to paste; *Save* (`Ctrl+S`) only saves. The original never changes, so any meme can be a template. Videos keep their sound. Not for animated WebP pictures. *Stickers*: *Add a picture on top…* puts another picture from your memes over the meme; drag it to move, its corner to resize. *Template*: *Keep as a template* keeps the picture as a blank meme with its texts where they are; *Add memes › From a template…* starts a meme from one of yours or from a list of popular blank memes (fetched from imgflip when you open that tab), and templates have their own view in the sidebar.
- **Edit videos and GIFs** (`E`, *Edit* in the viewer, or *Edit video…* / *Edit GIF…* in the right-click menu): a small clip editor like Medal's. The video is a clip on the timeline: drag its ends to trim it, split it at the playhead (`S`), click a clip and delete it (`Del`) and the rest closes up, or trim up to / from the playhead (`Q` / `W`). Crop with the handles on the picture (Free, Original, Square, 9:16, 16:9, 4:5), change the speed (0.5x to 4x) or turn the sound off (`M`) in the side panel. *Curve* under the speeds gives a speed that changes along the video: a line appears under the clips, click it to add a point and drag the point up (faster, to 4x) or down (slower, to 0.25x); the speed rises and falls smoothly between points, double-click removes a point, and the sound keeps its pitch and stays with the picture. The points stay with their footage when clips are cut. `Ctrl+scroll` zooms the timeline, `Ctrl+Z` / `Ctrl+Y` undo and redo. The preview plays the edit as it will come out. *Save as new* (`Ctrl+S`, the main button) keeps the original and adds the edit next to it. *Replace original* (`Ctrl+Shift+S`) puts the edit in its place: it keeps the folders, tags, title, note and place, and the original goes to the trash (Undo, or restore it from there). Saving takes a few seconds (only the kept parts are decoded; the result is never more bits per second than the original) and the edit uploads to the Discord vault like any new meme. An edited GIF stays a GIF with its exact colours. *Effects*: *Freeze frame here* (`F`) holds the frame at the playhead for a second (drag the still's end for longer), *Reverse* and *Boomerang* (forward, then back), *Zoom in on a point* (drag the target on the picture and the bar on the timeline for when), *Deep-fry*, and *Bass boost* for the sound. *Add a sound…* lays a sound or the sound of another video from your memes over the video, with its own volume and start. *Result: GIF* saves a video as a GIF.
- **Edit pictures** (double-click a picture, `E`, or *Edit picture…* in the right-click menu; `Enter` still opens the viewer): one editor for everything. Text (`T`, or double-click the picture where it should go; classic, clean or label style, any colour, drag to move, drag the corner to resize), a caption bar above, stickers (`S`), crop (free or a fixed shape), turn, mirror, and blur or pixelate parts (`B` / `P`, then drag over what to hide; each area has its own strength and can be a box or an oval). `Ctrl+Enter` saves and copies. With several pictures picked, `E` stitches them into one, under each other or side by side, in the order you choose. *Add a sound…* puts a sound from your memes under the picture, which makes a video. *Save as new* (`Ctrl+S`) keeps the original; *Replace original* (`Ctrl+Shift+S`) puts the edit in its place and the original in the trash.
- **Watch folders** (Settings): pick folders such as Downloads or a screenshot folder; memes saved there later are added by themselves (into a library folder you choose) and uploaded to the vault like any new meme. Files already there when you start watching are left alone, and half-downloaded files are skipped until they are finished.
- **Keys**:

  | Key | Action |
  | --- | --- |
  | `Ctrl+C` | Copy (paste into Discord to attach it, GIFs and videos included) |
  | `Ctrl+V` | Paste in: copied files, a link (X post, video, picture) or a copied picture |
  | `L` | Copy Discord link |
  | `T` | Tags: add or remove for every picked meme at once, with your tags one click away |
  | `F` | Favorite |
  | `M` | Move to a folder |
  | `A` | Add to more folders (no second copy of the file) |
  | `Ctrl+click` / tick box | Pick several memes, gaps allowed. The tick box (top-left of a tile, or the *Select* button) turns on select mode, where plain clicks tick memes; `Esc` ends it |
  | `Shift+click` | Everything in between (`Ctrl+Shift+click`, or `Shift+click` in select mode, adds it to what is already picked) |
  | `Ctrl+arrows`, `Ctrl+Space` | Move without changing the selection, then tick the meme you are on |
  | `Enter` | Open viewer |
  | `Del` | Move to trash (in the Trash: delete for good) |
  | `Shift+T` | Tag mode |
  | `E` | Edit a video, GIF or picture (several pictures: stitch them) |
  | `C` | Add text to a meme (saved as a new one; pictures open in the picture editor) |
  | `/` | Search |
  | `Ctrl+Shift+C` | Copy as a picture (for apps that don't take files; also in the right-click menu) |
  | `Ctrl+,` | Settings |
  | `?` | All keys |

- **Text in images (OCR)**: every new image and video is scanned in the background, and the normal search box finds memes by that text. Tags are only the ones you add yourself. You can fix the text by hand in the detail panel.
- **Folders**: a meme can be in any number of folders while its file is stored once. Press `M` (or right-click → *Move to folder…*) to move, `A` to add to more folders; type to find a folder or create one. Or drag memes onto a sidebar folder: drop to move, hold `Ctrl` to add. Folders can be dragged into other folders, or onto the *Folders* heading to go to the top level. Every folder change can be undone from the message at the bottom. Moving, renaming or deleting folders never affects Discord links.

## Discord

1. In the [Developer Portal](https://discord.com/developers/applications), create an application. Under **Bot**, turn on **Message Content Intent** and copy the token.
2. In the app, click **Discord**, paste the token and click *Invite to a server*. The token is stored in Windows Credential Manager.
3. Pick the server and the channels to import, and optionally a private **vault channel**.

What happens next:

- **Import**: each channel's history is imported once, 100 messages at a time, and progress is saved after every page. If you close the app, it continues where it stopped.
- **Downloads**: downloads are queued jobs. A failed download is retried with growing delays (2 s, 4 s, 8 s … up to 30 min) and moves to the back of the queue. Rate limits are respected.
  - Files over 25 MB download one at a time after everything else. *Skip files bigger than N MB* leaves huge files on Discord until you click *Download them anyway*.
  - Expired Discord links are refreshed automatically and don't count as failures.
  - The *Jobs* panel lists downloads that gave up, with *Retry*.
- **New posts** (optional): tick *Keep checking these channels* to pick up new posts every 2 minutes while the app is open.
- **Vault uploads**: memes you add locally are uploaded one at a time to the vault channel, so every meme has a Discord copy. A file over the server's upload limit goes up as a **smaller copy** that fits (videos at a lower bitrate, GIFs smaller, pictures as JPEG); your own file stays as it is, and the meme's details say the Discord copy is the smaller one. Switch this off in the panel to keep such files local only.
- **Not on Discord**: *Tidy up › Not on Discord* lists every meme with a file that has no Discord copy yet, with the reason in its details when an upload failed. *Upload now* sends them and tries failed ones again.
- **Threads and forums**: a channel's threads (open and closed) are imported with it, and forum channels can be ticked like any channel: every post in them is read. Their memes go into the channel's folder. Private threads the bot can't see are skipped.
- **Backups**: your library database (tags, folders, text in images, Discord links) is backed up to the vault channel once a week (change the number of days in the Discord panel; it skips the backup if nothing changed); the last 5 are kept. Meme files are already on Discord. On a new PC: connect the bot, pick the same server and vault, then *Restore…*; missing files are downloaded again from Discord.
- **Copy Discord link**: copies a working link to the meme with no upload. Expired links are refreshed through Discord's `attachments/refresh-urls` endpoint first. *Copy message link* (in the detail panel) gives a link that never expires.

### Using it from inside Discord

Section 5 of the Discord panel. It works while Meme Store is running (the tray counts), because the bot is the app itself.

- **`/meme`**: start typing and pick one of the suggestions (each shows the meme's title and the words on it) to post that meme: its Discord link, so nothing is uploaded, or the words of a text meme. Or type words and press Enter without picking: a preview only you can see opens, with ◀ ▶ to go through the matches and **Send** to post the one you want.
- **Save to Meme Store**: hold (phone) or right-click a message, then *Apps › Save to Meme Store*. Its pictures, videos, GIFs and sounds are added to the library, in no folder (see *Tidy up › No folder*). A message that only has a link (an X post, a video page) has that link fetched. From your own server the meme keeps pointing at that message; from anywhere else it is downloaded and goes to the vault like any new meme, because that message can be deleted by someone else.
- **Inbox channel**: pick a channel of your server. Memes and links posted there from then on are added the same way and get a ✅ once the app has them; what was posted while the app was closed is picked up when it starts.
- **In DMs and other servers**: click *Add to my account* and choose Authorize in the browser. The commands then follow you into any chat.
- Only you (the owner of the bot's application) can use the commands. *Let everyone in my server use /meme* opens the search, never the saving.
- `%APPDATA%\com.memestore.desktop\bot.log` lists what the bot did and, if it isn't listening, why.

## Layout

| Path | What |
| --- | --- |
| `crates/core` | SQLite schema and migrations, content-addressed storage, search, persistent job queue |
| `crates/media` | Thumbnails, perceptual hashes, ffmpeg probing and frames, video edits, text on memes, GIF conversion |
| `crates/ocr` | `OcrEngine` trait, Windows OCR engine |
| `crates/discord` | REST client (rate limits), history import, downloads, uploads, link refresh, backups, the live connection (`gateway.rs`) and the commands used inside Discord (`bot.rs`) |
| `crates/fetch` | Downloads from links: X posts (embed data, then fxtwitter), direct links, page previews, yt-dlp |
| `crates/vision` | Picture search: the CLIP model on ONNX Runtime (`onnxruntime.dll`, fetched by `src-tauri/build.rs` and shipped in the installer), its tokenizer, and the picture vectors (`vectors.db` next to the library) |
| `src-tauri` | Tauri app: commands, background workers, clipboard, Discord sync loop |
| `ui` | Svelte UI. `ui/mock/` is a dev-only harness: open `http://localhost:1420/mock/` after `npm run dev` to work on the UI without the backend |

Tests: `cargo test --workspace`. The Discord tests run against a mock HTTP server and cover 429s, expired links, deleted messages, partial downloads and resuming. The OCR pipeline test reads real meme fixtures.
