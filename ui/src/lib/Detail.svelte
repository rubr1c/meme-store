<script lang="ts">
  import Icon from "./Icon.svelte";
  import TagInput from "./TagInput.svelte";
  import { store, actions, toast } from "./store.svelte";
  import { api, fileSrc, formatBytes, formatDuration, displayName, type ItemDetail } from "./api";

  let detail = $state<ItemDetail | null>(null);
  let title = $state("");
  let note = $state("");
  let body = $state("");
  let loadSeq = 0;

  $effect(() => {
    const id = store.focusId;
    void store.detailVersion;
    const seq = ++loadSeq;
    if (id == null) {
      detail = null;
      return;
    }
    api.getItem(id).then(
      (d) => {
        if (seq !== loadSeq) return;
        const sameItem = detail?.id === d.id;
        detail = d;
        // Don't clobber text the user is editing.
        const active = document.activeElement as HTMLElement | null;
        if (!sameItem || active?.dataset.field !== "title") title = d.title;
        if (!sameItem || active?.dataset.field !== "note") note = d.note;
        if (!sameItem || active?.dataset.field !== "body") body = d.text_body;
      },
      () => seq === loadSeq && (detail = null),
    );
  });

  async function save(field: "title" | "note" | "text_body", value: string) {
    if (!detail || (detail as any)[field] === value) return;
    await api.updateItem(detail.id, { [field]: value });
    (detail as any)[field] = value;
    if (field === "title") store.patchItem(detail.id, { title: value });
    if (field === "text_body") store.patchItem(detail.id, { text_preview: value.slice(0, 280) });
  }

  async function addTag(names: string[]) {
    if (!detail) return;
    await api.addTags([detail.id], names);
    store.detailVersion++;
    store.refreshSidebar();
  }

  async function removeTag(name: string) {
    if (!detail) return;
    await api.removeTags([detail.id], [name]);
    store.detailVersion++;
    store.refreshSidebar();
  }

  async function bulkAdd(names: string[]) {
    await api.addTags(store.selectedIds, names);
    toast(`Tagged ${store.selected.size} memes`, "success");
    store.refreshAll();
  }

  let editingOcr = $state(false);
  let ocrDraft = $state("");
  $effect(() => {
    void store.focusId;
    editingOcr = false;
  });

  async function rescan(id: number) {
    await api.rescanText([id]);
    toast("Reading text again…");
    store.refreshJobs();
  }

  async function saveOcr(id: number) {
    await api.setOcrText(id, ocrDraft);
    editingOcr = false;
    store.detailVersion++;
    store.refreshSidebar();
  }

  function fmtDate(ms: number) {
    return new Date(ms).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  }

  let multi = $derived(store.selected.size > 1);
</script>

<aside class="detail">
  {#if multi}
    <div class="pad">
      <div class="multi-head">
        <span class="big mono">{store.selected.size}</span>
        <span class="muted">memes selected</span>
      </div>
      <div class="actions grid3">
        <button class="primary" onclick={() => actions.copyFiles(store.selectedIds)}><Icon name="copy" size={14} />Copy all</button>
        <button onclick={() => actions.copyDiscordLinks(store.selectedIds)}><Icon name="link" size={14} />Links</button>
        <button onclick={() => actions.toggleFavorite(store.selectedIds)}><Icon name="star" size={14} />Favorite</button>
      </div>

      <section>
        <div class="eyebrow lbl">Folders</div>
        <div class="actions">
          <button onclick={() => actions.openPicker("move", store.selectedIds)} title="Move to another folder (M)"><Icon name="folder" size={14} />Move to…</button>
          <button onclick={() => actions.openPicker("add", store.selectedIds)} title="Also put in other folders, without a second copy (A)"><Icon name="folder-plus" size={14} />Add to…</button>
          {#if store.folderId != null}
            <button onclick={() => actions.removeFromFolder(store.selectedIds, store.folderId!)} title="Take out of this folder only"><Icon name="x" size={14} />Remove from here</button>
          {/if}
        </div>
        <p class="faint hint">Or drag the selection onto a sidebar folder: drop to move, hold <kbd>Ctrl</kbd> to add.</p>
      </section>

      <section>
        <label class="eyebrow lbl" for="bulk-tags">Add tags to all</label>
        <TagInput id="bulk-tags" tags={[]} onAdd={bulkAdd} onRemove={() => {}} />
      </section>

      <section>
        {#if store.view === "trash"}
          <button class="full" onclick={() => actions.restore(store.selectedIds)}><Icon name="refresh" size={14} />Restore {store.selected.size} memes</button>
          <button class="danger full" onclick={() => actions.deleteForever(store.selectedIds)}><Icon name="trash" size={14} />Delete {store.selected.size} for good</button>
        {:else}
          <button class="danger full" onclick={() => actions.remove(store.selectedIds)}><Icon name="trash" size={14} />Move {store.selected.size} memes to the trash</button>
        {/if}
      </section>
    </div>
  {:else if detail}
    {@const d = detail}
    <div class="preview">
      {#if d.kind === "text"}
        <div class="textprev selectable">{d.text_body}</div>
      {:else if d.kind === "video"}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={fileSrc(d.media_path)} poster={fileSrc(d.thumb_path)} controls loop preload="metadata"></video>
      {:else if d.kind === "audio"}
        <div class="soundprev">
          {#if d.thumb_path}<img src={fileSrc(d.thumb_path)} alt="" draggable="false" />{/if}
          {#key d.id}
            <audio src={fileSrc(d.media_path)} controls preload="metadata"></audio>
          {/key}
        </div>
      {:else}
        <button class="imgbtn" onclick={() => (store.viewerId = d.id)} title="Open viewer (Enter)">
          <img src={fileSrc(d.media_path)} alt="" draggable="false" />
        </button>
      {/if}
      <span class="kind mono">{(d.kind === "image" || d.kind === "audio") && d.ext ? d.ext.toUpperCase() : d.kind.toUpperCase()}{d.duration_ms ? ` · ${formatDuration(d.duration_ms)}` : ""}</span>
    </div>

    <div class="pad">
      <div class="titlerow">
        <input
          type="text"
          class="title"
          data-field="title"
          aria-label="Name"
          placeholder={displayName({ ...d, title: "" })}
          bind:value={title}
          onblur={() => save("title", title)}
          onkeydown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
        />
        <button class="ghost icon fav" class:on={d.favorite} title={d.favorite ? "Unfavorite (F)" : "Favorite (F)"} aria-label="Favorite" aria-pressed={d.favorite} onclick={() => actions.toggleFavorite([d.id])}>
          <Icon name="star" fill={d.favorite} />
        </button>
      </div>

      <div class="sync mono" class:on={d.discord.length > 0}>
        <span class="sdot"></span>
        {#if d.discord.length}
          On Discord{d.discord.length > 1 ? ` · ${d.discord.length} copies` : ""}{d.discord.every((r) => r.shrunk) ? ` · smaller copy (${formatBytes(d.discord[0].size)})` : ""}
        {:else if d.kind === "text"}
          Local only
        {:else if d.upload_state === "failed"}
          <span class="why" title={d.upload_error ?? ""}>Not on Discord: {d.upload_error ?? "the upload failed"}</span>
        {:else if d.upload_state === "running"}
          Uploading to the vault…
        {:else if d.upload_state === "queued"}
          Waiting to upload to the vault
        {:else if store.discord?.settings.vault_channel_id}
          Local · will upload to the vault
        {:else}
          Local only
        {/if}
      </div>

      <div class="actions copy">
        {#if d.kind === "text"}
          <button class="primary wide" onclick={() => actions.copyText(d.id)}><Icon name="copy" size={14} />Copy text</button>
        {:else}
          <button class="primary wide" onclick={() => actions.copyFiles([d.id])} title="Copy. Ctrl+V in Discord attaches it (Ctrl+C)"><Icon name="copy" size={14} />Copy</button>
          <button onclick={() => actions.copyDiscordLinks([d.id])} title="Copy a Discord link, no upload needed (L)"><Icon name="link" size={14} />Link</button>
          <button class="icon" onclick={() => api.revealItem(d.id)} title="Show in Explorer" aria-label="Show in Explorer"><Icon name="external" size={14} /></button>
        {/if}
      </div>

      <section>
        <label class="eyebrow lbl" for="tags">Tags</label>
        <TagInput id="tags" tags={d.tags} onAdd={addTag} onRemove={removeTag} />
      </section>

      <section>
        <div class="eyebrow lbl">Folders</div>
        <div class="folders">
          {#each d.folders as f (f.id)}
            <span class="fchip" title={f.path}>
              <button class="name" onclick={() => store.setFolder(f.id)}><Icon name="folder" size={12} />{f.path}</button>
              <button class="x" title="Take out of this folder" aria-label="Take out of {f.path}" onclick={() => actions.removeFromFolder([d.id], f.id)}><Icon name="x" size={11} /></button>
            </span>
          {/each}
          <button class="ghost addf" onclick={() => actions.openPicker("add", [d.id])} title="Put in more folders, no second copy (A)">
            <Icon name="plus" size={12} />{d.folders.length ? "Add" : "Add to a folder"}
          </button>
          {#if d.folders.length}
            <button class="ghost addf" onclick={() => actions.openPicker("move", [d.id])} title="Move to another folder (M)">Move…</button>
          {/if}
        </div>
      </section>

      {#if d.kind === "text"}
        <section>
          <label class="eyebrow lbl" for="body">Text</label>
          <textarea id="body" data-field="body" rows="8" bind:value={body} onblur={() => save("text_body", body)}></textarea>
        </section>
      {:else if d.kind !== "audio"}
        <section>
          <div class="lblrow">
            <span class="eyebrow lbl">Text found in meme</span>
            <span class="lbl-actions">
              {#if d.ocr_text != null}
                <button class="ghost tiny" title="Fix the text by hand" onclick={() => { editingOcr = !editingOcr; ocrDraft = d.ocr_text ?? ""; }}>{editingOcr ? "Cancel" : "Edit"}</button>
              {/if}
              <button class="ghost tiny" title="Read the text again" aria-label="Read the text again" onclick={() => rescan(d.id)}><Icon name="refresh" size={11} /></button>
            </span>
          </div>
          {#if editingOcr}
            <textarea rows="4" bind:value={ocrDraft}></textarea>
            <button class="tiny-save" onclick={() => saveOcr(d.id)}>Save text</button>
          {:else if d.ocr_text == null}
            <div class="faint small">{store.info?.ocr ? "Waiting to be scanned…" : "No OCR engine available"}</div>
          {:else if d.ocr_text.trim() === ""}
            <div class="faint small">No text found</div>
          {:else}
            <div class="ocr selectable">{d.ocr_text}</div>
          {/if}
        </section>
      {/if}

      <section>
        <label class="eyebrow lbl" for="note">Note</label>
        <textarea id="note" data-field="note" rows="2" placeholder="Context, where it's from…" bind:value={note} onblur={() => save("note", note)}></textarea>
      </section>

      {#if d.discord.length}
        <section>
          <div class="eyebrow lbl">Discord</div>
          {#each d.discord as r (r.id)}
            <div class="dref">
              <Icon name="discord" size={13} />
              <span class="grow">{r.origin === "uploaded" ? "Vault upload" : "Posted"} <span class="faint mono">{new Date(r.posted_at).toLocaleDateString()}{r.shrunk ? ` · smaller copy, ${formatBytes(r.size)}` : ""}</span></span>
              <button class="ghost icon" title="Copy message link" aria-label="Copy message link" onclick={() => api.copyText(`https://discord.com/channels/${r.guild_id}/${r.channel_id}/${r.message_id}`).then(() => toast("Message link copied", "success"))}>
                <Icon name="link" size={13} />
              </button>
            </div>
          {/each}
        </section>
      {/if}

      <section>
        <div class="eyebrow lbl">Details</div>
        <dl class="meta">
          <dt>Type</dt><dd>{d.kind === "audio" ? "sound" : d.kind}{d.ext ? ` · .${d.ext}` : ""}</dd>
          {#if d.width}<dt>Size</dt><dd>{d.width}×{d.height}{d.size ? ` · ${formatBytes(d.size)}` : ""}</dd>
          {:else if d.kind === "audio" && d.size}<dt>Size</dt><dd>{formatBytes(d.size)}</dd>{/if}
          {#if d.duration_ms}<dt>Length</dt><dd>{formatDuration(d.duration_ms)}</dd>{/if}
          {#if d.source_name}<dt>Original</dt><dd class="selectable ellipsis" title={d.source_name}>{d.source_name}</dd>{/if}
          <dt>Added</dt><dd>{fmtDate(d.added_at)}</dd>
          {#if Math.abs(d.created_at - d.added_at) > 60_000}<dt>Created</dt><dd>{fmtDate(d.created_at)}</dd>{/if}
        </dl>
      </section>

      <section>
        {#if store.view === "trash"}
          <button class="full" onclick={() => actions.restore([d.id])}><Icon name="refresh" size={14} />Restore</button>
          <button class="danger full" onclick={() => actions.deleteForever([d.id])}><Icon name="trash" size={14} />Delete for good</button>
        {:else}
          <button class="danger full" onclick={() => actions.remove([d.id])}><Icon name="trash" size={14} />Move to trash</button>
        {/if}
      </section>
    </div>
  {:else}
    {@const s = store.info?.stats}
    <div class="pad nothing">
      <div class="eyebrow">Collection</div>
      {#if s}
        <div class="total"><span class="big mono">{s.items.toLocaleString()}</span><span class="muted">memes · {formatBytes(s.bytes)}</span></div>
        <div class="stats">
          <div><span class="mono">{s.images.toLocaleString()}</span>images</div>
          <div><span class="mono">{s.gifs.toLocaleString()}</span>GIFs</div>
          <div><span class="mono">{s.videos.toLocaleString()}</span>videos</div>
          <div><span class="mono">{s.texts.toLocaleString()}</span>text</div>
          <!-- Six boxes: once there are sounds they take the place of "untagged" (Tidy up has it). -->
          {#if s.sounds}<div><span class="mono">{s.sounds.toLocaleString()}</span>sounds</div>{/if}
          <div><span class="mono">{s.favorites.toLocaleString()}</span>favorites</div>
          {#if !s.sounds}<div><span class="mono">{s.untagged.toLocaleString()}</span>untagged</div>{/if}
        </div>
        <div class="synced">
          <div class="synced-row"><span>On Discord</span><span class="mono">{s.on_discord.toLocaleString()} / {s.items.toLocaleString()}</span></div>
          <div class="meter"><span style:width="{s.items ? Math.min(100, (s.on_discord / s.items) * 100) : 0}%"></span></div>
        </div>
      {/if}
      <p class="muted pick">Select a meme to see its preview, tags and actions.</p>

      <div class="eyebrow">Keys</div>
      <dl class="keys">
        <dt><kbd>Ctrl</kbd><kbd>C</kbd></dt><dd>copy</dd>
        <dt><kbd>Ctrl</kbd><kbd>V</kbd></dt><dd>paste in a file, picture or link</dd>
        <dt><kbd>L</kbd></dt><dd>copy Discord link</dd>
        <dt><kbd>T</kbd> <kbd>F</kbd></dt><dd>tags · favorite</dd>
        <dt><kbd>M</kbd> <kbd>A</kbd></dt><dd>move · add to folder</dd>
        <dt><kbd>Enter</kbd></dt><dd>open viewer</dd>
        <dt><kbd>Del</kbd></dt><dd>delete</dd>
        <dt><kbd>Ctrl</kbd>+click</dt><dd>pick several, gaps allowed</dd>
        <dt><kbd>/</kbd></dt><dd>search</dd>
      </dl>
    </div>
  {/if}
</aside>

<style>
  .detail {
    width: 332px;
    background: var(--bg-1);
    border-left: 1px solid var(--line);
    overflow-y: auto;
  }
  .pad {
    padding: 14px 16px 18px;
  }
  section {
    padding-top: 14px;
    margin-top: 14px;
    border-top: 1px solid var(--line);
  }
  .lbl {
    display: block;
    margin: 0 0 8px;
  }
  .lblrow {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 8px;
  }
  .lblrow .lbl {
    margin: 0;
  }
  .lbl-actions {
    display: flex;
    gap: 2px;
  }

  /* Preview: the meme first. */
  .preview {
    position: relative;
    background: var(--bg);
    border-bottom: 1px solid var(--line);
    display: grid;
    place-items: center;
    min-height: 200px;
    max-height: 360px;
  }
  .preview img,
  .preview video {
    max-width: 100%;
    max-height: 360px;
    display: block;
  }
  .soundprev {
    width: 100%;
    display: flex;
    flex-direction: column;
    background: #000;
  }
  .soundprev img {
    width: 100%;
  }
  .soundprev audio {
    width: 100%;
    height: 40px;
  }
  .imgbtn {
    padding: 0;
    border: none;
    background: none;
    border-radius: 0;
    cursor: zoom-in;
  }
  .imgbtn:hover:not(:disabled) {
    background: none;
  }
  .kind {
    position: absolute;
    left: 10px;
    top: 10px;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.04em;
    padding: 2px 6px;
    border-radius: 3px;
    background: color-mix(in srgb, var(--bg) 82%, transparent);
    color: var(--text-2);
    pointer-events: none;
  }
  .textprev {
    padding: 18px;
    white-space: pre-wrap;
    line-height: 1.55;
    max-height: 360px;
    overflow: auto;
    width: 100%;
  }

  .titlerow {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .title {
    flex: 1;
    min-width: 0;
    font-size: 15px;
    font-weight: 650;
    background: transparent;
    border-color: transparent;
    padding: 4px 6px;
    margin-left: -7px;
  }
  .fav {
    color: var(--text-3);
  }
  .fav.on {
    color: var(--accent);
  }
  .sync {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11px;
    color: var(--text-3);
    margin: 2px 0 12px;
  }
  .sdot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    border: 1px solid var(--text-3);
  }
  .sync.on {
    color: var(--text-2);
  }
  .sync .why {
    color: var(--warn);
    white-space: normal;
    line-height: 1.35;
  }
  .sync:has(.why) {
    align-items: flex-start;
  }
  .sync:has(.why) .sdot {
    margin-top: 4px;
    flex: none;
  }
  .sync.on .sdot {
    background: var(--accent);
    border-color: var(--accent);
  }

  .actions {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .actions.copy {
    flex-wrap: nowrap;
  }
  .actions.copy button {
    height: 32px;
    padding: 0 10px;
  }
  .actions.copy button.icon {
    width: 32px;
    padding: 0;
    justify-content: center;
    flex: none;
  }
  .actions.copy .wide {
    flex: 1;
    justify-content: center;
  }
  .actions.grid3 {
    display: grid;
    grid-template-columns: 1.3fr 1fr 1fr;
  }
  .actions.grid3 button {
    justify-content: center;
    height: 32px;
  }

  .tiny {
    padding: 2px 6px;
    font-size: 11px;
    color: var(--text-2);
  }
  .tiny-save {
    margin-top: 6px;
    padding: 3px 10px;
    font-size: 12px;
  }
  .folders {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    align-items: center;
  }
  .fchip {
    display: inline-flex;
    align-items: center;
    max-width: 100%;
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    font-size: 12px;
  }
  .fchip button {
    background: none;
    border: none;
    padding: 3px 4px 3px 7px;
    gap: 5px;
    min-width: 0;
  }
  .fchip button:hover:not(:disabled) {
    background: none;
    color: var(--text);
  }
  .fchip .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .fchip .x {
    color: var(--text-3);
    padding: 3px 6px 3px 2px;
  }
  .addf {
    font-size: 12px;
    padding: 3px 7px;
    gap: 4px;
    color: var(--text-2);
  }
  .ocr {
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 8px 10px;
    white-space: pre-wrap;
    font: 12px/1.5 var(--mono);
    color: var(--text-2);
    max-height: 160px;
    overflow: auto;
  }
  .small {
    font-size: 12px;
  }
  .dref {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12px;
    color: var(--text-2);
  }
  .dref .mono {
    font-size: 11px;
    margin-left: 4px;
  }
  .grow {
    flex: 1;
  }
  .meta {
    display: grid;
    grid-template-columns: 64px 1fr;
    gap: 5px 10px;
    font-size: 12px;
    margin: 0;
  }
  .meta dt {
    color: var(--text-3);
  }
  .meta dd {
    margin: 0;
    color: var(--text-2);
    font-family: var(--mono);
    font-size: 11.5px;
    min-width: 0;
  }
  .ellipsis {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .full {
    width: 100%;
    justify-content: center;
  }
  .hint {
    font-size: 12px;
    line-height: 1.5;
    margin: 10px 0 0;
  }

  /* Multi-selection */
  .multi-head {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin: 4px 0 14px;
  }

  /* Empty selection: the collection at a glance. */
  .big {
    font-size: 28px;
    font-weight: 600;
    letter-spacing: -0.02em;
    color: var(--text);
  }
  .nothing .eyebrow {
    margin-bottom: 10px;
  }
  .total {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin-bottom: 12px;
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 1px;
    background: var(--line);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .stats div {
    background: var(--bg-1);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 11px;
    color: var(--text-3);
  }
  .stats .mono {
    font-size: 14px;
    color: var(--text);
  }
  .synced {
    margin-top: 12px;
  }
  .synced-row {
    display: flex;
    justify-content: space-between;
    font-size: 12px;
    color: var(--text-2);
    margin-bottom: 6px;
  }
  .synced-row .mono {
    font-size: 11px;
  }
  .meter {
    height: 3px;
    background: var(--bg-3);
    border-radius: 2px;
    overflow: hidden;
  }
  .meter span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .pick {
    margin: 18px 0 22px;
    font-size: 12px;
  }
  .keys {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 7px 12px;
    align-items: center;
    margin: 0;
    font-size: 12px;
  }
  .keys dt {
    display: flex;
    gap: 3px;
    color: var(--text-3);
    font-size: 11px;
  }
  .keys dd {
    margin: 0;
    color: var(--text-2);
  }
</style>
