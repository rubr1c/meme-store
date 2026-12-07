<script lang="ts">
  import { untrack } from "svelte";
  import { store, toast } from "./store.svelte";
  import { api } from "./api";

  let { onClose, initialBody = "" }: { onClose: () => void; initialBody?: string } = $props();
  let title = $state("");
  let body = $state(untrack(() => initialBody));
  let tags = $state("");
  let folder = $state<string>(store.folderId == null ? "" : String(store.folderId));

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!body.trim()) return toast("Write or paste the text first", "error");
    try {
      const id = await api.createTextItem(
        title,
        body,
        folder === "" ? null : Number(folder),
        tags.split(",").map((t) => t.trim()).filter(Boolean),
      );
      onClose();
      toast("Text meme saved", "success");
      await store.refreshAll();
      store.select(id);
    } catch (err) {
      toast(String(err), "error");
    }
  }
</script>

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && onClose()}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form class="dialog" onsubmit={save} onkeydown={(e) => e.key === "Escape" && onClose()}>
    <h3>New text meme</h3>
    <!-- svelte-ignore a11y_autofocus -->
    <input type="text" placeholder="Title (optional)" bind:value={title} autofocus />
    <textarea rows="10" placeholder="Paste the copypasta here…" bind:value={body}></textarea>
    <input type="text" placeholder="Tags, comma separated" bind:value={tags} />
    <select bind:value={folder}>
      <option value="">Unfiled</option>
      {#each [...store.folders].sort((x, y) => store.folderPath(x.id).localeCompare(store.folderPath(y.id))) as f (f.id)}<option value={String(f.id)}>{store.folderPath(f.id)}</option>{/each}
    </select>
    <div class="buttons">
      <button type="button" onclick={onClose}>Cancel</button>
      <button type="submit" class="primary">Save</button>
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(8, 9, 10, 0.62);
    display: grid;
    place-items: center;
    z-index: 120;
  }
  .dialog {
    width: 560px;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 18px;
    display: grid;
    gap: 10px;
  }
  h3 {
    margin: 0 0 4px;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
