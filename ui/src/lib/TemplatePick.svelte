<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import { api, fileSrc, displayName, type ItemSummary, type PopularTemplate } from "./api";
  import { store, toast } from "./store.svelte";

  // Start a meme from a blank one: your own templates, or a popular one from the internet
  // (which is added to your library as a template the first time it is picked).
  let tab = $state<"mine" | "popular">("mine");
  let query = $state("");
  let mine = $state<ItemSummary[]>([]);
  let popular = $state<PopularTemplate[] | null>(null);
  let failed = $state("");
  let busy = $state<string | null>(null);
  let input = $state<HTMLInputElement>();

  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const fits = (name: string) => words.every((w) => name.toLowerCase().includes(w));
  let shownMine = $derived(mine.filter((t) => fits(displayName(t))));
  let shownPopular = $derived((popular ?? []).filter((t) => fits(t.name)));

  onMount(async () => {
    input?.focus();
    try {
      mine = (await api.search({ query: "is:template", folder_id: null, sort: "auto", offset: 0, limit: 500 })).items;
    } catch (e) {
      toast(String(e), "error");
    }
    // Nothing of your own yet: show the popular ones straight away.
    if (!mine.length) show("popular");
  });

  async function show(t: "mine" | "popular") {
    tab = t;
    if (t !== "popular" || popular) return;
    failed = "";
    try {
      popular = await api.templatePopular();
    } catch (e) {
      failed = String(e);
    }
  }
  const close = () => (store.showTemplates = false);
  function open(id: number) {
    close();
    store.pictureText = true;
    store.pictureIds = [id];
  }
  async function add(t: PopularTemplate) {
    if (busy) return;
    busy = t.id;
    try {
      const id = await api.templateAdd(t.url, t.name);
      store.backgroundRefresh(true);
      open(id);
    } catch (e) {
      toast(String(e), "error");
    } finally {
      busy = null;
    }
  }
  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (tab === "mine" && shownMine[0]) open(shownMine[0].id);
      else if (tab === "popular" && shownPopular[0]) add(shownPopular[0]);
    }
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="modal-backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && close()}>
  <div class="modal" role="dialog" aria-label="Start from a template">
    <div class="modal-head">
      <h3>Start from a template</h3>
      <button class="ghost icon" onclick={close} aria-label="Close"><Icon name="x" /></button>
    </div>
    <div class="find">
      <div class="seg">
        <button class:on={tab === "mine"} onclick={() => show("mine")}>Yours{mine.length ? ` ${mine.length}` : ""}</button>
        <button class:on={tab === "popular"} onclick={() => show("popular")}>Popular</button>
      </div>
      <Icon name="search" size={14} />
      <input type="text" bind:this={input} bind:value={query} placeholder={tab === "mine" ? "Search your templates" : "Search popular templates"} aria-label="Search templates" />
    </div>
    <div class="modal-body list">
      {#if tab === "mine"}
        {#each shownMine as t (t.id)}
          <button class="tile" onclick={() => open(t.id)} title={displayName(t)}>
            <img src={fileSrc(t.thumb_path ?? t.media_path)} alt="" loading="lazy" draggable="false" />
            <span>{displayName(t).replace(/ \(template\)\.\w+$/, "")}</span>
          </button>
        {:else}
          <p class="faint empty">
            {#if mine.length}Nothing found{:else}No templates of your own yet.<br />Open a blank meme picture, press <kbd>C</kbd> and choose <i>Keep as a template</i>, or pick a popular one.{/if}
          </p>
        {/each}
      {:else if failed}
        <p class="faint empty">{failed}<br /><button class="retry" onclick={() => ((popular = null), show("popular"))}>Try again</button></p>
      {:else if !popular}
        <p class="faint empty">Getting the popular ones…</p>
      {:else}
        {#each shownPopular as t (t.id)}
          <button class="tile" class:busy={busy === t.id} onclick={() => add(t)} disabled={busy != null} title="{t.name}: adds it to your templates">
            <img src={t.url} alt="" loading="lazy" draggable="false" referrerpolicy="no-referrer" />
            <span>{busy === t.id ? "Adding…" : t.name}</span>
          </button>
        {:else}
          <p class="faint empty">Nothing found</p>
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
  .modal {
    width: 720px;
  }
  .find {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 16px;
    color: var(--text-3);
    border-bottom: 1px solid var(--line);
  }
  .find .seg {
    margin-right: 6px;
    color: var(--text);
  }
  .find .seg button {
    padding: 4px 10px;
  }
  .find input {
    flex: 1;
    border: none;
    background: transparent;
    padding: 4px 0;
    color: var(--text);
  }
  .list {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(120px, 1fr));
    gap: 10px;
    min-height: 300px;
    align-content: start;
  }
  .tile {
    padding: 0;
    flex-direction: column;
    align-items: stretch;
    gap: 0;
    overflow: hidden;
    background: var(--bg);
  }
  .tile img {
    width: 100%;
    aspect-ratio: 1;
    object-fit: cover;
    display: block;
  }
  .tile span {
    padding: 5px 7px 6px;
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    text-align: left;
    color: var(--text-2);
  }
  .tile.busy img {
    opacity: 0.4;
  }
  .empty {
    grid-column: 1 / -1;
    text-align: center;
    margin: 60px 20px;
    line-height: 1.7;
  }
  .retry {
    margin-top: 8px;
  }
</style>
