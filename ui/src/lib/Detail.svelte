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
      <h3>{store.selected.size} selected</h3>
      <div class="actions">
        <button onclick={() => actions.copyFiles(store.selectedIds)}><Icon name="copy" />Copy files</button>
        <button onclick={() => actions.copyDiscordLinks(store.selectedIds)}><Icon name="link" />Copy links</button>
        <button onclick={() => actions.toggleFavorite(store.selectedIds)}><Icon name="star" />Favorite</button>
      </div>
      <div class="lbl">Folders</div>
      <div class="actions">
        <button onclick={() => actions.openPicker("move", store.selectedIds)} title="Move to another folder (M)"><Icon name="folder" />Move to…</button>
        <button onclick={() => actions.openPicker("add", store.selectedIds)} title="Also put in other folders, without a second copy (A)"><Icon name="folder-plus" />Add to folders…</button>
        {#if store.folderId != null}
          <button onclick={() => actions.removeFromFolder(store.selectedIds, store.folderId!)} title="Take out of this folder only">Remove from this folder</button>
        {/if}
      </div>
      <label class="lbl" for="bulk-tags">Add tags to all</label>
      <TagInput id="bulk-tags" tags={[]} onAdd={bulkAdd} onRemove={() => {}} />
      <p class="faint hint">Or drag the selection onto a folder in the sidebar: drop to move, hold <kbd>Ctrl</kbd> to add.</p>
      <button class="danger full" onclick={() => actions.remove(store.selectedIds)}><Icon name="trash" />Delete {store.selected.size} memes</button>
    </div>
  {:else if detail}
    {@const d = detail}
    <div class="preview">
      {#if d.kind === "text"}
        <div class="textprev selectable">{d.text_body}</div>
      {:else if d.kind === "video"}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={fileSrc(d.media_path)} poster={fileSrc(d.thumb_path)} controls loop preload="metadata"></video>
      {:else}
        <button class="imgbtn" onclick={() => (store.viewerId = d.id)} title="Open viewer">
          <img src={fileSrc(d.media_path)} alt="" draggable="false" />
        </button>
      {/if}
    </div>

    <div class="pad">
      <div class="titlerow">
        <input
          type="text"
          class="title"
          data-field="title"
          placeholder={displayName({ ...d, title: "" })}
          bind:value={title}
          onblur={() => save("title", title)}
          onkeydown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
        />
        <button class="ghost icon fav" class:on={d.favorite} title="Favorite (F)" onclick={() => actions.toggleFavorite([d.id])}>
          <Icon name="star" fill={d.favorite} />
        </button>
      </div>

      <div class="actions">
        {#if d.kind === "text"}
          <button class="primary" onclick={() => actions.copyText(d.id)}><Icon name="copy" />Copy text</button>
        {:else}
          <button class="primary" onclick={() => actions.copyFiles([d.id])} title="Paste into Discord to attach the file"><Icon name="copy" />Copy file</button>
          <button onclick={() => actions.copyImage(d.id)} title="Copy the picture itself"><Icon name="image" />Image</button>
          <button onclick={() => actions.copyDiscordLinks([d.id])} title="Copy a Discord link, no upload needed (L)"><Icon name="link" />Link</button>
          <button class="icon" onclick={() => api.revealItem(d.id)} title="Show in Explorer"><Icon name="external" /></button>
        {/if}
      </div>

      <label class="lbl" for="tags">Tags</label>
      <TagInput id="tags" tags={d.tags} onAdd={addTag} onRemove={removeTag} />

      <div class="lbl">Folders</div>
      <div class="folders">
        {#each d.folders as f (f.id)}
          <span class="fchip" title={f.path}>
            <button class="name" onclick={() => store.setFolder(f.id)}><Icon name="folder" size={12} />{f.path}</button>
            <button class="x" title="Take out of this folder" onclick={() => actions.removeFromFolder([d.id], f.id)}><Icon name="x" size={11} /></button>
          </span>
        {/each}
        <button class="ghost addf" onclick={() => actions.openPicker("add", [d.id])} title="Put in more folders, no second copy (A)">
          <Icon name="plus" size={12} />{d.folders.length ? "Add" : "Add to a folder"}
        </button>
        {#if d.folders.length}
          <button class="ghost addf" onclick={() => actions.openPicker("move", [d.id])} title="Move to another folder (M)">Move…</button>
        {/if}
      </div>

      {#if d.kind === "text"}
        <label class="lbl" for="body">Text</label>
        <textarea id="body" data-field="body" rows="8" bind:value={body} onblur={() => save("text_body", body)}></textarea>
      {/if}

      {#if d.kind !== "text"}
        <div class="lblrow">
          <span class="lbl">Text found in meme</span>
          <span>
            {#if d.ocr_text != null}
              <button class="ghost tiny" title="Fix the text by hand" onclick={() => { editingOcr = !editingOcr; ocrDraft = d.ocr_text ?? ""; }}>{editingOcr ? "Cancel" : "Edit"}</button>
            {/if}
            <button class="ghost tiny" title="Read the text again" onclick={() => rescan(d.id)}><Icon name="refresh" size={11} /></button>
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
      {/if}

      <label class="lbl" for="note">Note</label>
      <textarea id="note" data-field="note" rows="2" placeholder="Context, where it's from…" bind:value={note} onblur={() => save("note", note)}></textarea>

      {#if d.discord.length}
        <div class="lbl">On Discord</div>
        {#each d.discord as r (r.id)}
          <div class="dref">
            <Icon name="discord" size={13} />
            <span class="grow">{r.origin === "uploaded" ? "Vault upload" : "Posted"} · {new Date(r.posted_at).toLocaleDateString()}</span>
            <button class="ghost icon" title="Copy message link" onclick={() => api.copyText(`https://discord.com/channels/${r.guild_id}/${r.channel_id}/${r.message_id}`).then(() => toast("Message link copied", "success"))}>
              <Icon name="link" size={13} />
            </button>
          </div>
        {/each}
      {/if}

      <dl class="meta">
        <dt>Type</dt><dd>{d.kind.toUpperCase()}{d.ext ? ` · .${d.ext}` : ""}</dd>
        {#if d.width}<dt>Size</dt><dd>{d.width}×{d.height}{d.size ? ` · ${formatBytes(d.size)}` : ""}</dd>{/if}
        {#if d.duration_ms}<dt>Length</dt><dd>{formatDuration(d.duration_ms)}</dd>{/if}
        {#if d.source_name}<dt>Original</dt><dd class="selectable ellipsis" title={d.source_name}>{d.source_name}</dd>{/if}
        <dt>Added</dt><dd>{fmtDate(d.added_at)}</dd>
        {#if Math.abs(d.created_at - d.added_at) > 60_000}<dt>Created</dt><dd>{fmtDate(d.created_at)}</dd>{/if}
      </dl>

      <button class="danger full" onclick={() => actions.remove([d.id])}><Icon name="trash" />Delete</button>
    </div>
  {:else}
    <div class="pad nothing">
      <p class="muted">Select a meme to see its tags and details.</p>
      <div class="keys faint">
        <div><kbd>Ctrl</kbd>+<kbd>C</kbd> copy file</div>
        <div><kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> copy image</div>
        <div><kbd>L</kbd> copy Discord link</div>
        <div><kbd>T</kbd> add tags · <kbd>F</kbd> favorite</div>
        <div><kbd>M</kbd> move to folder · <kbd>A</kbd> add to folder</div>
        <div><kbd>Enter</kbd> view · <kbd>Del</kbd> delete</div>
        <div><kbd>Ctrl</kbd>+click or the tick box: pick several, gaps allowed</div>
        <div><kbd>/</kbd> or <kbd>Ctrl</kbd>+<kbd>F</kbd> search</div>
      </div>
    </div>
  {/if}
</aside>

<style>
  .detail {
    width: 330px;
    background: var(--bg-1);
    border-left: 1px solid var(--line);
    overflow-y: auto;
  }
  .pad {
    padding: 14px;
  }
  .preview {
    background: #0b0b0e;
    border-bottom: 1px solid var(--line);
    display: grid;
    place-items: center;
    min-height: 180px;
    max-height: 300px;
  }
  .preview img,
  .preview video {
    max-width: 100%;
    max-height: 300px;
    display: block;
  }
  .imgbtn {
    padding: 0;
    border: none;
    background: none;
    border-radius: 0;
  }
  .textprev {
    padding: 16px;
    white-space: pre-wrap;
    max-height: 300px;
    overflow: auto;
    width: 100%;
  }
  h3 {
    margin: 0 0 12px;
  }
  .titlerow {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .title {
    flex: 1;
    font-size: 15px;
    font-weight: 600;
    background: transparent;
    border-color: transparent;
    padding: 4px 6px;
    margin-left: -6px;
  }
  .title:hover {
    border-color: var(--line);
  }
  .fav.on {
    color: #fbbf24;
  }
  .actions {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    margin: 10px 0 4px;
  }
  .lbl {
    display: block;
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-3);
    margin: 14px 0 6px;
  }
  .lblrow {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .tiny {
    padding: 1px 6px;
    font-size: 11px;
    color: var(--text-2);
    margin-top: 8px;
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
    border-radius: 7px;
    font-size: 12px;
  }
  .fchip button {
    background: none;
    border: none;
    padding: 3px 4px 3px 7px;
    gap: 5px;
    min-width: 0;
  }
  .fchip .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fchip .x {
    opacity: 0.6;
    padding: 3px 6px 3px 2px;
  }
  .fchip .x:hover {
    opacity: 1;
  }
  .addf {
    font-size: 12px;
    padding: 3px 7px;
    gap: 4px;
    color: var(--text-2);
  }
  .ocr {
    background: var(--bg-2);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 8px 10px;
    white-space: pre-wrap;
    font-size: 12px;
    max-height: 160px;
    overflow: auto;
  }
  .small {
    font-size: 12px;
  }
  .dref {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
  }
  .grow {
    flex: 1;
  }
  .meta {
    display: grid;
    grid-template-columns: 70px 1fr;
    gap: 4px 8px;
    font-size: 12px;
    margin: 16px 0;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    color: var(--text-2);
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
    margin-top: 16px;
  }
  .nothing {
    margin-top: 40px;
    text-align: center;
  }
  .keys {
    display: grid;
    gap: 6px;
    font-size: 12px;
    margin-top: 20px;
  }
</style>
