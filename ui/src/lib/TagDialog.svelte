<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import TagInput from "./TagInput.svelte";
  import { store, toast } from "./store.svelte";
  import { api } from "./api";

  // Tag editor (T): tags apply as you add or remove them; Enter on an empty box or Esc closes.
  const ids = store.tagIds ?? [];
  const many = ids.length > 1;
  let have = $state<[string, number][]>([]);
  let changed = false;

  async function load() {
    try {
      have = await api.tagsFor(ids);
    } catch (e) {
      toast(String(e), "error");
    }
  }
  onMount(load);

  /** Tags every selected meme already has (no point suggesting those). */
  let onAll = $derived(have.filter(([, n]) => n === ids.length).map(([name]) => ({ name, source: "manual" })));
  let popular = $derived.by(() => {
    const skip = new Set(onAll.map((t) => t.name));
    return store.tags.filter((t) => !skip.has(t.name)).slice(0, 14);
  });

  async function add(names: string[]) {
    if (!names.length) return;
    await api.addTags(ids, names);
    changed = true;
    await load();
  }
  async function remove(name: string) {
    await api.removeTags(ids, [name]);
    changed = true;
    await load();
  }

  function close() {
    store.tagIds = null;
    if (changed) {
      store.detailVersion++;
      store.refreshAll();
    }
  }
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && (e.preventDefault(), close())} />

<div class="modal-backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && close()}>
  <div class="modal" role="dialog" aria-label="Tags">
    <div class="modal-head">
      <h3>{many ? `Tags · ${ids.length} memes` : "Tags"}</h3>
      <button class="ghost icon" onclick={close} title="Done (Esc)" aria-label="Done"><Icon name="x" /></button>
    </div>
    <div class="modal-body">
      <div class="have">
        {#each have as [name, n] (name)}
          <span class="chip">
            {name}{#if many}<span class="faint count">{n === ids.length ? "all" : `${n}/${ids.length}`}</span>{/if}
            <button class="ghost icon x" title={many ? "Remove from all of them" : "Remove"} onclick={() => remove(name)}><Icon name="x" size={11} /></button>
          </span>
        {:else}
          <span class="faint">{many ? "None of them have tags yet." : "No tags yet."}</span>
        {/each}
      </div>
      <TagInput id="tag-dialog" tags={onAll} showChips={false} autofocus onAdd={add} onRemove={remove} onEmptyEnter={close}
        placeholder={many ? `Add a tag to all ${ids.length} (Enter, or comma for several)` : "Add a tag (Enter, or comma for several)"} />
      {#if popular.length}
        <div class="eyebrow lbl">Your tags</div>
        <div class="popular">
          {#each popular as t (t.id)}
            <button class="pill" onclick={() => add([t.name])}><Icon name="plus" size={11} />{t.name}<span class="faint">{t.count}</span></button>
          {/each}
        </div>
      {/if}
      <p class="faint hint">Changes are saved right away. <kbd>Enter</kbd> on an empty box or <kbd>Esc</kbd> closes.</p>
    </div>
  </div>
</div>

<style>
  .have {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: 10px;
    min-height: 24px;
    align-items: center;
  }
  .count {
    margin-left: 6px;
    font-size: 11px;
  }
  .x {
    padding: 2px 4px;
    margin-left: 2px;
  }
  .lbl {
    margin: 14px 0 8px;
  }
  .popular {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .pill {
    padding: 3px 8px;
    font-size: 12px;
    gap: 5px;
  }
  .hint {
    margin: 14px 0 0;
    font-size: 12px;
  }
</style>
