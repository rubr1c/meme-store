<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store, actions } from "./store.svelte";
  import { fileSrc, displayName } from "./api";

  let item = $derived(store.items[store.indexOf(store.viewerId ?? -1)]);

  function step(d: number) {
    const i = store.indexOf(store.viewerId ?? -1);
    const next = store.items[i + d];
    if (next) {
      store.viewerId = next.id;
      store.select(next.id);
    }
  }

  function onKey(e: KeyboardEvent) {
    const ctrl = e.ctrlKey || e.metaKey;
    if (e.key === "Escape") store.viewerId = null;
    else if (e.key === "ArrowRight") step(1);
    else if (e.key === "ArrowLeft") step(-1);
    else if (ctrl && e.shiftKey && e.key.toLowerCase() === "c" && item) actions.copyImage(item.id);
    else if (ctrl && e.key.toLowerCase() === "c" && item) actions.copyFiles([item.id]);
    else if (e.key.toLowerCase() === "f" && item) actions.toggleFavorite([item.id]);
    else if (e.key.toLowerCase() === "l" && item) actions.copyDiscordLinks([item.id]);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:window onkeydowncapture={onKey} />

{#if item}
  <div class="viewer" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.viewerId = null)}>
    <div class="bar">
      <span class="name">{displayName(item)}</span>
      <div class="spacer"></div>
      {#if item.kind === "text"}
        <button onclick={() => actions.copyText(item.id)}><Icon name="copy" />Copy text</button>
      {:else}
        <button class="primary" onclick={() => actions.copyFiles([item.id])}><Icon name="copy" />Copy file</button>
        <button onclick={() => actions.copyImage(item.id)}><Icon name="image" />Copy image</button>
        <button onclick={() => actions.copyDiscordLinks([item.id])}><Icon name="link" />Discord link</button>
      {/if}
      <button class="icon" class:fav={item.favorite} onclick={() => actions.toggleFavorite([item.id])}><Icon name="star" fill={item.favorite} /></button>
      <button class="icon" title="Close (Esc)" onclick={() => (store.viewerId = null)}><Icon name="x" /></button>
    </div>
    <button class="nav left" onclick={() => step(-1)} title="Previous (←)"><Icon name="chevron" size={22} /></button>
    <div class="stage" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.viewerId = null)}>
      {#if item.kind === "text"}
        <div class="text selectable">{item.text_preview}</div>
      {:else if item.kind === "video"}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={fileSrc(item.media_path)} controls autoplay loop></video>
      {:else}
        <img src={fileSrc(item.media_path)} alt="" draggable="false" />
      {/if}
    </div>
    <button class="nav right" onclick={() => step(1)} title="Next (→)"><Icon name="chevron" size={22} /></button>
  </div>
{/if}

<style>
  .viewer {
    position: fixed;
    inset: 0;
    z-index: 80;
    background: rgba(11, 12, 13, 0.96);
    display: grid;
    grid-template-rows: auto 1fr;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
  }
  .name {
    font-weight: 600;
  }
  .spacer {
    flex: 1;
  }
  .stage {
    display: grid;
    place-items: center;
    min-height: 0;
    padding: 0 70px 30px;
  }
  .stage img,
  .stage video {
    max-width: 100%;
    max-height: calc(100vh - 100px);
    object-fit: contain;
  }
  .text {
    max-width: 760px;
    white-space: pre-wrap;
    font-size: 16px;
    line-height: 1.6;
    background: var(--bg-1);
    padding: 24px;
    border-radius: 10px;
    max-height: calc(100vh - 120px);
    overflow: auto;
  }
  .nav {
    position: fixed;
    top: 50%;
    transform: translateY(-50%);
    background: rgba(255, 255, 255, 0.06);
    border: none;
    border-radius: 50%;
    width: 44px;
    height: 44px;
    justify-content: center;
  }
  .nav.left {
    left: 14px;
  }
  .nav.left :global(svg) {
    transform: rotate(180deg);
  }
  .nav.right {
    right: 14px;
  }
  .fav {
    color: var(--accent);
  }
</style>
