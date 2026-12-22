<script lang="ts">
  import { onMount, tick } from "svelte";
  import Icon from "./Icon.svelte";
  import TagInput from "./TagInput.svelte";
  import { store, toast } from "./store.svelte";
  import { api, fileSrc, displayName, type ItemDetail, type ItemSummary } from "./api";

  // Tag mode: one meme at a time, big, with the tag box ready. The list is fixed when it
  // starts, so memes that get their first tag don't drop out of "No tags" while you work.
  let list = $state<ItemSummary[]>([]);
  let index = $state(0);
  let detail = $state<ItemDetail | null>(null);
  let tagged = $state(0);
  /** Tags added in this session, latest first: the next meme often needs the same. */
  let recent = $state<string[]>([]);
  let changed = false;
  let inputKey = $state(0);

  let item = $derived(list[index]);

  onMount(async () => {
    try {
      const res = await api.search({ ...store.currentRequest(), offset: 0, limit: 5000 });
      list = res.items.filter((i) => i.kind !== "text" || i.text_preview);
      const start = store.focusId == null ? 0 : list.findIndex((i) => i.id === store.focusId);
      index = Math.max(0, start);
      if (!list.length) close();
    } catch (e) {
      toast(String(e), "error");
      close();
    }
  });

  $effect(() => {
    const id = item?.id;
    if (id == null) return;
    let live = true;
    detail = null;
    api.getItem(id).then((d) => live && (detail = d), () => {});
    return () => {
      live = false;
    };
  });

  let have = $derived(new Set(detail?.tags.map((t) => t.name.toLowerCase()) ?? []));

  /** Your tags whose name shows up in the meme's text, title or note. */
  let fromText = $derived.by(() => {
    if (!detail) return [];
    const text = ` ${[detail.ocr_text ?? "", detail.title, detail.note, detail.text_body]
      .join(" ")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, " ")} `;
    return store.tags
      .filter((t) => !have.has(t.name.toLowerCase()) && t.name.length >= 3)
      .filter((t) => text.includes(` ${t.name.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim()} `))
      .slice(0, 8)
      .map((t) => t.name);
  });
  let lately = $derived(recent.filter((n) => !have.has(n) && !fromText.includes(n)).slice(0, 6));
  let popular = $derived(
    store.tags
      .map((t) => t.name)
      .filter((n) => !have.has(n.toLowerCase()) && !fromText.includes(n) && !lately.includes(n))
      .slice(0, 12),
  );

  async function add(names: string[]) {
    if (!item || !names.length) return;
    const wasBare = (detail?.tags.length ?? 0) === 0;
    await api.addTags([item.id], names);
    changed = true;
    if (wasBare) tagged++;
    recent = [...names.map((n) => n.trim().toLowerCase()), ...recent.filter((r) => !names.includes(r))].slice(0, 12);
    detail = await api.getItem(item.id);
    store.refreshSidebarSoon();
  }
  async function remove(name: string) {
    if (!item) return;
    await api.removeTags([item.id], [name]);
    changed = true;
    detail = await api.getItem(item.id);
  }

  async function go(d: number) {
    const next = index + d;
    if (next >= list.length) {
      toast(tagged ? `Done: ${tagged} memes got tags` : "That was the last one", "success");
      return close();
    }
    if (next < 0) return;
    index = next;
    inputKey++;
    await tick();
    document.getElementById("tagmode-input")?.focus();
  }

  function close() {
    store.tagMode = false;
    if (changed) store.refreshAll();
  }

  function onKey(e: KeyboardEvent) {
    const typing = (document.getElementById("tagmode-input") as HTMLInputElement | null)?.value ?? "";
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (!typing && (e.key === "ArrowRight" || e.key === "PageDown")) {
      e.preventDefault();
      go(1);
    } else if (!typing && (e.key === "ArrowLeft" || e.key === "PageUp")) {
      e.preventDefault();
      go(-1);
    }
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="mode">
  <div class="bar">
    <Icon name="tag" />
    <span class="title">Tag mode</span>
    {#if list.length}<span class="faint mono">{index + 1} / {list.length}</span>{/if}
    {#if tagged}<span class="done">{tagged} tagged</span>{/if}
    <div class="spacer"></div>
    <span class="faint keys"><kbd>Enter</kbd> on an empty box: next · <kbd>←</kbd> <kbd>→</kbd> move · <kbd>Esc</kbd> stop</span>
    <button class="icon" title="Stop (Esc)" aria-label="Stop" onclick={close}><Icon name="x" /></button>
  </div>

  {#if item}
    <div class="stage">
      {#if item.kind === "text"}
        <div class="text">{item.text_preview}</div>
      {:else if item.kind === "video"}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={fileSrc(item.media_path)} autoplay muted loop controls></video>
      {:else if item.kind === "audio"}
        <!-- Played once, so you know what you are tagging. -->
        <div class="sound">
          {#if item.thumb_path}<img src={fileSrc(item.thumb_path)} alt="" draggable="false" />{/if}
          {#key item.id}
            <audio src={fileSrc(item.media_path)} controls autoplay></audio>
          {/key}
        </div>
      {:else}
        <img src={fileSrc(item.media_path)} alt="" draggable="false" />
      {/if}
      <button class="nav left" onclick={() => go(-1)} title="Previous (←)" disabled={index === 0}><Icon name="chevron" size={22} /></button>
      <button class="nav right" onclick={() => go(1)} title="Next (→)"><Icon name="chevron" size={22} /></button>
    </div>

    <aside class="panel">
      <div class="name" title={displayName(item)}>{displayName(item)}</div>

      <div class="eyebrow">Tags</div>
      <div class="chips">
        {#each detail?.tags ?? [] as t (t.name)}
          <span class="chip">{t.name}<button class="ghost icon x" title="Remove" onclick={() => remove(t.name)}><Icon name="x" size={11} /></button></span>
        {:else}
          <span class="faint">None yet</span>
        {/each}
      </div>
      {#key inputKey}
        <TagInput id="tagmode-input" tags={[]} showChips={false} autofocus onAdd={add} onRemove={remove}
          onEmptyEnter={() => go(1)} placeholder="Type a tag, Enter (empty Enter = next)" />
      {/key}

      {#if fromText.length}
        <div class="eyebrow">In its text</div>
        <div class="chips">
          {#each fromText as n (n)}<button class="pill hot" onclick={() => add([n])}><Icon name="plus" size={11} />{n}</button>{/each}
        </div>
      {/if}
      {#if lately.length}
        <div class="eyebrow">Just used</div>
        <div class="chips">
          {#each lately as n (n)}<button class="pill" onclick={() => add([n])}><Icon name="plus" size={11} />{n}</button>{/each}
        </div>
      {/if}
      {#if popular.length}
        <div class="eyebrow">Your tags</div>
        <div class="chips">
          {#each popular as n (n)}<button class="pill" onclick={() => add([n])}><Icon name="plus" size={11} />{n}</button>{/each}
        </div>
      {/if}

      {#if detail?.ocr_text?.trim()}
        <div class="eyebrow">Text in it</div>
        <p class="ocr selectable">{detail.ocr_text}</p>
      {/if}
    </aside>
  {/if}
</div>

<style>
  .mode {
    position: fixed;
    inset: 0;
    z-index: 85;
    background: color-mix(in srgb, var(--bg) 97%, transparent);
    display: grid;
    grid-template-rows: auto 1fr;
    grid-template-columns: 1fr 340px;
  }
  .bar {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--line);
  }
  .title {
    font-weight: 600;
  }
  .done {
    font-size: 12px;
    color: var(--accent-text);
    background: var(--accent-soft);
    padding: 2px 8px;
    border-radius: 999px;
  }
  .spacer {
    flex: 1;
  }
  .keys {
    font-size: 12px;
  }
  .sound {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    width: min(560px, 80%);
  }
  .sound img {
    width: 100%;
    border-radius: 10px;
    background: #000;
  }
  .sound audio {
    width: 100%;
  }
  .stage {
    position: relative;
    display: grid;
    place-items: center;
    min-height: 0;
    min-width: 0;
    padding: 20px 70px;
  }
  .stage img,
  .stage video {
    max-width: 100%;
    max-height: calc(100vh - 110px);
    object-fit: contain;
  }
  .text {
    max-width: 680px;
    white-space: pre-wrap;
    font-size: 16px;
    line-height: 1.6;
    background: var(--bg-1);
    padding: 24px;
    border-radius: 10px;
    max-height: calc(100vh - 140px);
    overflow: auto;
  }
  .nav {
    position: absolute;
    top: 50%;
    transform: translateY(-50%);
    background: color-mix(in srgb, var(--text) 6%, transparent);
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
  .panel {
    background: var(--bg-1);
    border-left: 1px solid var(--line);
    padding: 14px 16px;
    overflow-y: auto;
    min-height: 0;
  }
  .name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    margin-bottom: 4px;
  }
  .eyebrow {
    margin: 16px 0 8px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    margin-bottom: 10px;
  }
  .x {
    padding: 2px 4px;
    margin-left: 2px;
  }
  .pill {
    padding: 3px 8px;
    font-size: 12px;
    gap: 5px;
  }
  .pill.hot {
    border-color: var(--accent-line);
    color: var(--accent-text);
  }
  .ocr {
    margin: 0;
    white-space: pre-wrap;
    line-height: 1.5;
    color: var(--text-2);
    font-size: 13px;
  }
</style>
