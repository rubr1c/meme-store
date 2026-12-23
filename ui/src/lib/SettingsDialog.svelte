<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import Icon from "./Icon.svelte";
  import { store, toast } from "./store.svelte";
  import { api, type WatchFolder } from "./api";
  import { THEMES, savedTheme, setTheme } from "./themes";

  let theme = $state(savedTheme());

  let hotkey = $state("");
  let autopaste = $state(true);
  let recording = $state(false);
  let watches = $state<WatchFolder[]>([]);
  let version = $state("");
  let autostart = $state(false);
  let vision = $derived(store.vision);
  let visionBusy = $state(false);
  async function setVision(on: boolean) {
    visionBusy = true;
    try {
      store.vision = on ? await api.visionEnable() : await api.visionDisable();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      visionBusy = false;
    }
  }
  let root = $derived(store.info?.root ?? "");

  /** Library folders by full path, for "put new memes in". */
  let folderChoices = $derived(
    store.folders.map((f) => ({ id: f.id, path: store.folderPath(f.id) })).sort((a, b) => a.path.localeCompare(b.path)),
  );

  onMount(async () => {
    try {
      const s = await api.pickerSettings();
      hotkey = s.hotkey;
      autopaste = s.autopaste;
      watches = await api.watchList();
      version = await api.appVersion();
      autostart = await api.autostartGet();
    } catch (e) {
      toast(String(e), "error");
    }
  });

  async function setAutostart(on: boolean) {
    try {
      autostart = await api.autostartSet(on);
    } catch (e) {
      autostart = !on;
      toast(String(e), "error");
    }
  }

  const shown = (h: string) => h.replace(/Super/g, "Win").replace(/\+/g, " + ");

  function keyName(code: string): string | null {
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit\d$/.test(code)) return code.slice(5);
    if (/^(Shift|Control|Alt|Meta|OS)(Left|Right)?$/.test(code)) return null;
    return code;
  }

  async function onKey(e: KeyboardEvent) {
    if (!recording) {
      if (e.key === "Escape") store.showSettings = false;
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") return void (recording = false);
    const key = keyName(e.code);
    if (!key) return;
    const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
    if (!mods.length && !/^F\d/.test(key)) return toast("Use at least one of Ctrl, Alt, Shift or Win with the key", "error");
    recording = false;
    try {
      hotkey = await api.pickerSetHotkey([...mods, key].join("+"));
      toast(`Quick picker: ${shown(hotkey)}`, "success");
    } catch (err) {
      toast(String(err), "error");
    }
  }

  async function setAutopaste(on: boolean) {
    autopaste = on;
    await api.pickerSetAutopaste(on);
  }

  let newWatchFolder = $state<number | null>(null);
  async function addWatch() {
    const dir = await open({ directory: true, title: "Watch a folder for new memes" });
    if (!dir || Array.isArray(dir)) return;
    try {
      watches = await api.watchAdd(dir, newWatchFolder);
      toast("Watching it: new memes saved there are added by themselves", "success", 4000);
    } catch (e) {
      toast(String(e), "error");
    }
  }
  async function removeWatch(path: string) {
    watches = await api.watchRemove(path);
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="modal-backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.showSettings = false)}>
  <div class="modal" role="dialog" aria-label="Settings">
    <div class="modal-head">
      <h3>Settings</h3>
      <button class="ghost icon" onclick={() => (store.showSettings = false)} title="Close (Esc)" aria-label="Close"><Icon name="x" /></button>
    </div>
    <div class="modal-body">
      <section>
        <div class="eyebrow">Quick picker</div>
        <div class="row">
          <span>Shortcut from any app</span>
          <button class:rec={recording} onclick={() => (recording = !recording)} title="Click, then press the new shortcut">
            {recording ? "Press the new shortcut… (Esc cancels)" : shown(hotkey)}
          </button>
        </div>
        <label class="row">
          <span>Paste for me <span class="faint">(otherwise it only copies)</span></span>
          <input type="checkbox" checked={autopaste} onchange={(e) => setAutopaste(e.currentTarget.checked)} />
        </label>
      </section>

      <section>
        <div class="eyebrow">Windows</div>
        <label class="row">
          <span>Start with Windows <span class="faint">(in the tray, ready for the picker shortcut)</span></span>
          <input type="checkbox" checked={autostart} onchange={(e) => setAutostart(e.currentTarget.checked)} />
        </label>
      </section>

      <section>
        <div class="eyebrow">Look</div>
        <div class="themes" role="radiogroup" aria-label="Theme">
          {#each THEMES as t (t.id)}
            <button class="theme" class:on={theme === t.id} role="radio" aria-checked={theme === t.id} onclick={() => (setTheme(t.id), (theme = t.id))} title={t.name}>
              <span class="swatch" style:background={t.surface[0]} style:border-color={t.surface[5]}>
                <i style:background={t.surface[1]}></i>
                <b style:background={t.text[0]}></b>
                <em style:background={t.accent[0]}></em>
              </span>
              <span class="tname">{t.name}</span>
            </button>
          {/each}
        </div>
        <div class="row">
          <span>Layout</span>
          <div class="seg">
            <button class:on={store.layout === "grid"} onclick={() => store.setLayout("grid")}><Icon name="grid" size={13} />Squares</button>
            <button class:on={store.layout === "rows"} onclick={() => store.setLayout("rows")}><Icon name="image" size={13} />Rows (whole memes)</button>
          </div>
        </div>
        <div class="row">
          <span>Size</span>
          <input type="range" min="110" max="360" step="10" bind:value={store.tileSize}
            oninput={() => localStorage.setItem("tileSize", String(store.tileSize))} aria-label="Tile size" />
        </div>
      </section>

      {#if vision?.available}
        <section>
          <div class="eyebrow">Picture search</div>
          <p class="muted small">Find memes by what they show (“cat on a skateboard”), even with nothing written on them, and get <b>More like this</b> in the right-click menu. It runs on this PC: nothing is sent anywhere.</p>
          {#if !vision.on}
            <div class="row">
              <span>Off <span class="faint">({vision.installed ? "ready to use" : `needs a one-time download of ${vision.size_mb} MB`})</span></span>
              <button class="primary" disabled={visionBusy} onclick={() => setVision(true)}>{vision.installed ? "Switch on" : `Download and switch on`}</button>
            </div>
          {:else}
            <div class="row">
              {#if vision.downloading != null}
                <span class="grow">Downloading… {Math.round(vision.downloading * 100)}%<span class="meter"><i style:width="{vision.downloading * 100}%"></i></span></span>
              {:else if !vision.installed}
                <span class="grow warn">{vision.error ?? "The download didn't finish."}</span>
                <button disabled={visionBusy} onclick={() => setVision(true)}>Try again</button>
              {:else if vision.known < vision.total}
                <span class="grow">Looking at your memes… {vision.known.toLocaleString()} of {vision.total.toLocaleString()}<span class="meter"><i style:width="{(vision.known / Math.max(1, vision.total)) * 100}%"></i></span></span>
              {:else}
                <span>On <span class="faint">({vision.total.toLocaleString()} memes known; new ones are added by themselves)</span></span>
              {/if}
              <button disabled={visionBusy} onclick={() => setVision(false)} title="Switch it off and delete the downloaded model. What it learned about your memes is kept.">Switch off</button>
            </div>
            {#if vision.error && vision.installed}<p class="warn small">{vision.error}</p>{/if}
          {/if}
        </section>
      {/if}

      <section>
        <div class="eyebrow">Watch folders</div>
        <p class="muted small">Memes saved into these folders (your Downloads, a screenshot folder…) are added by themselves. Only new files; the originals stay where they are.</p>
        {#each watches as w (w.path)}
          <div class="watch">
            <Icon name="folder" size={14} />
            <span class="path" title={w.path}>{w.path}</span>
            <span class="faint">→ {w.folder_id == null ? "no folder" : store.folderPath(w.folder_id)}</span>
            <button class="ghost icon" title="Stop watching" aria-label="Stop watching" onclick={() => removeWatch(w.path)}><Icon name="x" size={13} /></button>
          </div>
        {/each}
        <div class="row">
          <select bind:value={newWatchFolder} aria-label="Put new memes in">
            <option value={null}>Put new memes in no folder</option>
            {#each folderChoices as f (f.id)}
              <option value={f.id}>Put them in {f.path}</option>
            {/each}
          </select>
          <button onclick={addWatch}><Icon name="plus" size={13} />Watch a folder…</button>
        </div>
      </section>

      <section>
        <div class="eyebrow">Discord</div>
        <div class="row">
          <span>Biggest file Discord takes <span class="faint">(10 MB without Nitro)</span></span>
          <span class="mb">
            <input type="number" min="1" max="500" value={store.discordMb} aria-label="Discord upload limit in MB"
              onchange={async (e) => (store.discordMb = await api.setDiscordCopyLimit(Number(e.currentTarget.value) || 10))} />
            MB
          </span>
        </div>
        <p class="muted small">Bigger memes get <b>Copy for Discord</b> in the right-click menu and the viewer: it makes a smaller copy that fits (the original stays as it is).</p>
        <div class="row">
          <span class="muted">Server, channels, vault uploads and backups</span>
          <button onclick={() => { store.showSettings = false; store.showDiscord = true; }}><Icon name="discord" size={13} />Discord settings…</button>
        </div>
      </section>

      <section>
        <div class="eyebrow">Library</div>
        <div class="row">
          <span class="path faint" title={root}>{root}</span>
          <button onclick={() => api.openLibraryFolder()}><Icon name="external" size={13} />Open</button>
        </div>
        <div class="row">
          <span class="faint">Meme Store {version}</span>
          <button class="ghost" onclick={() => { store.showSettings = false; store.showShortcuts = true; }}>Keyboard shortcuts <kbd>?</kbd></button>
        </div>
      </section>
    </div>
  </div>
</div>

<style>
  section {
    padding: 6px 0 12px;
    border-bottom: 1px solid var(--line);
  }
  section:last-child {
    border-bottom: none;
  }
  .eyebrow {
    margin: 8px 0 10px;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-height: 34px;
  }
  label.row {
    cursor: pointer;
  }
  .row select {
    flex: 1;
    min-width: 0;
  }
  .small {
    font-size: 12px;
    margin: 0 0 8px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .warn {
    color: var(--warn);
  }
  .meter {
    display: block;
    height: 4px;
    margin-top: 6px;
    border-radius: 2px;
    background: var(--surface-3);
    overflow: hidden;
  }
  .meter i {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.3s;
  }
  .watch {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 0;
  }
  .path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .themes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(92px, 1fr));
    gap: 8px;
    margin-bottom: 10px;
  }
  .theme {
    display: grid;
    gap: 5px;
    padding: 5px 5px 6px;
    background: none;
    border-color: transparent;
    justify-items: stretch;
  }
  .theme:hover {
    background: var(--bg-2);
  }
  .theme.on {
    border-color: var(--accent-line);
    background: var(--accent-soft);
  }
  .swatch {
    position: relative;
    display: block;
    height: 44px;
    border-radius: var(--radius-sm);
    border: 1px solid;
    overflow: hidden;
  }
  .swatch i {
    position: absolute;
    inset: 0 auto 0 0;
    width: 30%;
  }
  .swatch b {
    position: absolute;
    left: 40%;
    top: 12px;
    width: 34%;
    height: 4px;
    border-radius: 2px;
    opacity: 0.85;
  }
  .swatch em {
    position: absolute;
    left: 40%;
    bottom: 10px;
    width: 22%;
    height: 9px;
    border-radius: 3px;
  }
  .tname {
    font-size: 11.5px;
    text-align: center;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .theme.on .tname {
    color: var(--accent-text);
  }
  button.rec {
    border-color: var(--accent-line);
    color: var(--accent-text);
  }
  input[type="range"] {
    width: 220px;
  }
  .mb {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
  }
  .mb input {
    width: 70px;
  }
</style>
