<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./Icon.svelte";
  import { store, toast, confirm } from "./store.svelte";
  import MemePick from "./MemePick.svelte";
  import { api, fileSrc, displayName, type ItemDetail, type ItemSummary } from "./api";
  import { draw, layBar, laySticker, layText, outputSize, type Bar, type MemeText, type Sticker, type Style } from "./memeText";
  import { loadPicture } from "./pictureEdit";

  // Put text on a picture, GIF or video: a caption bar above it, and texts on it that can be
  // dragged anywhere. The words are drawn here (memeText.ts) and laid over the meme when saving
  // (crates/media/src/caption.rs). Stickers are other pictures from the library, laid on the
  // meme under the words and drawn into the same overlay. It always becomes a new meme.
  let { id }: { id: number } = $props();

  const STYLES: { s: Style; label: string }[] = [
    { s: "classic", label: "Classic" },
    { s: "clean", label: "Clean" },
    { s: "label", label: "Label" },
  ];
  const COLORS = [
    ["#ffffff", "White"],
    ["#000000", "Black"],
    ["#ffe14d", "Yellow"],
    ["#ff4b4b", "Red"],
    ["#5ad1ff", "Blue"],
    ["#7ee36b", "Green"],
  ];
  const BAR_SIZES = [
    { v: 0.78, label: "S" },
    { v: 1, label: "M" },
    { v: 1.35, label: "L" },
  ];

  let item = $state<ItemDetail | null>(null);
  let stage = $state<HTMLDivElement>();
  let frame = $state<HTMLDivElement>();
  let canvas = $state<HTMLCanvasElement>();
  let video = $state<HTMLVideoElement>();
  let room = $state({ w: 0, h: 0 });
  /** The meme's size in the result. */
  let size = $state<{ w: number; h: number } | null>(null);
  let bar = $state<Bar>({ text: "", dark: false, size: 1 });
  const blank = { x: 0.5, w: 0.96, size: 0.14, style: "classic" as Style, color: "#ffffff", text: "" };
  let texts = $state<MemeText[]>([
    { ...blank, id: 1, y: 0.02, anchor: "top" },
    { ...blank, id: 2, y: 0.98, anchor: "bottom" },
  ]);
  let selected = $state<number | null>(1);
  let saving = $state<number | null>(null);
  let nextId = 3;
  let stickers = $state<Sticker[]>([]);
  /** The sticker that is picked (its handle shows, Delete removes it). */
  let picked = $state<number | null>(null);
  let pickingSticker = $state(false);

  let sel = $derived(texts.find((t) => t.id === selected));
  let top = $derived(size ? layBar(bar, size.w, size.h) : null);
  let total = $derived(size && top ? { w: size.w, h: size.h + top.height } : null);
  let fit = $derived.by(() => {
    if (!total || !room.w) return { w: 0, h: 0, k: 1 };
    const k = Math.min((room.w - 40) / total.w, (room.h - 40) / total.h, 3);
    return { w: total.w * k, h: total.h * k, k };
  });
  let changed = $derived(!!bar.text.trim() || texts.some((t) => t.text.trim()) || stickers.length > 0);
  /** Where each text is; empty ones show their name in its place. */
  const laid = (t: MemeText, s: { w: number; h: number }) => layText(t.text.trim() ? t : { ...t, text: "Text" }, s.w, s.h);

  onMount(() => {
    api.getItem(id).then(
      (d) => {
        item = d;
        isTemplate = d.template;
        useLayout(d.template_layout);
      },
      (e) => (toast(String(e), "error"), (store.textId = null)),
    );
    const un = listen<{ id: number; progress: number }>("edit-progress", (e) => {
      if (e.payload.id === id && saving != null) saving = e.payload.progress;
    });
    focusText(1);
    return () => {
      un.then((f) => f());
    };
  });
  $effect(() => {
    if (!stage) return;
    const el = stage;
    const ro = new ResizeObserver(() => (room = { w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  });
  $effect(() => {
    if (canvas && size && fit.w) draw(canvas, size.w, size.h, bar, texts, Math.min(fit.k * devicePixelRatio, 1), stickers);
  });

  function loaded(w: number, h: number) {
    if (item && w && h) size = outputSize(w, h, item.kind);
  }
  const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

  async function focusText(i: number) {
    selected = i;
    await tick();
    document.getElementById(`meme-text-${i}`)?.focus();
  }
  function add() {
    const last = sel ?? texts[texts.length - 1];
    const t: MemeText = { ...blank, ...(last ? { style: last.style, color: last.color } : {}), id: nextId++, w: 0.6, size: 0.1, y: 0.5, anchor: "mid" };
    texts.push(t);
    focusText(t.id);
  }
  function remove(i: number) {
    texts = texts.filter((t) => t.id !== i);
    if (selected === i) selected = null;
  }
  // ---- stickers

  async function addSticker(it: ItemSummary) {
    pickingSticker = false;
    const src = fileSrc(it.media_path);
    if (!src) return;
    try {
      const img = await loadPicture(src);
      if (!img.naturalWidth || !size) return;
      const ratio = img.naturalHeight / img.naturalWidth;
      // A third of the meme's width to start with, but never taller than half of it.
      const w = Math.min(0.34, (0.5 * size.h) / (ratio * size.w));
      const s: Sticker = { id: nextId++, name: displayName(it), img, x: 0.5, y: 0.5, w, ratio };
      stickers.push(s);
      picked = s.id;
      selected = null;
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), "error");
    }
  }
  function removeSticker(i: number) {
    stickers = stickers.filter((s) => s.id !== i);
    if (picked === i) picked = null;
  }
  /** Move a sticker, or resize it by its corner. */
  function dragSticker(e: PointerEvent, s: Sticker, mode: "move" | "size") {
    if (e.button !== 0 || !frame || !size || !total || saving != null) return;
    e.preventDefault();
    e.stopPropagation();
    picked = s.id;
    selected = null;
    const r = frame.getBoundingClientRect();
    const w = r.width;
    const h = (r.height * size.h) / total.h;
    const from = { x: s.x, y: s.y, w: s.w };
    const middle = { x: r.left + s.x * w, y: r.bottom - h + s.y * h };
    const far = (ev: PointerEvent) => Math.max(8, Math.hypot(ev.clientX - middle.x, ev.clientY - middle.y));
    const start = far(e);
    const move = (ev: PointerEvent) => {
      const now = stickers.find((k) => k.id === s.id);
      if (!now) return;
      if (mode === "move") {
        const x = from.x + (ev.clientX - e.clientX) / w;
        now.x = Math.abs(x - 0.5) < 0.015 ? 0.5 : clamp(x, 0, 1);
        now.y = clamp(from.y + (ev.clientY - e.clientY) / h, 0, 1);
      } else now.w = clamp((from.w * far(ev)) / start, 0.03, 2);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  // ---- templates

  let isTemplate = $state(false);
  /** Where the texts are and how they look, without the words. */
  const layoutNow = () =>
    JSON.stringify({ v: 1, bar: { dark: bar.dark, size: bar.size }, texts: texts.map(({ x, y, anchor, w, size, style, color }) => ({ x, y, anchor, w, size, style, color })) });
  /** Start with a template's text boxes. */
  function useLayout(json: string | null) {
    if (!json) return;
    try {
      const l = JSON.parse(json);
      const num = (v: unknown, lo: number, hi: number, d: number) => (typeof v === "number" && isFinite(v) ? clamp(v, lo, hi) : d);
      const list: MemeText[] = (Array.isArray(l.texts) ? l.texts : []).slice(0, 20).map((t: Record<string, unknown>) => ({
        id: nextId++,
        text: "",
        x: num(t.x, 0, 1, 0.5),
        y: num(t.y, 0, 1, 0.5),
        anchor: t.anchor === "top" || t.anchor === "bottom" ? t.anchor : "mid",
        w: num(t.w, 0.1, 1, 0.6),
        size: num(t.size, 0.03, 0.6, 0.1),
        style: STYLES.some((s) => s.s === t.style) ? (t.style as Style) : "classic",
        color: typeof t.color === "string" && /^#[0-9a-f]{6}$/i.test(t.color) ? t.color : "#ffffff",
      }));
      if (!list.length) return;
      texts = list;
      bar = { text: "", dark: !!l.bar?.dark, size: num(l.bar?.size, 0.5, 2, 1) };
      focusText(list[0].id);
    } catch {
      /* an unreadable layout: the usual top and bottom text */
    }
  }
  async function keepTemplate(on: boolean) {
    try {
      await api.templateSet(id, on, on ? layoutNow() : null);
      const was = isTemplate;
      isTemplate = on;
      toast(on ? (was ? "Template updated: its texts start where they are now" : "Kept as a template: Add memes › From a template") : "No longer a template", "success", 4000);
      store.refreshAll();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  const nameOf = (t: MemeText) => (t.id === 1 ? "Top text" : t.id === 2 ? "Bottom text" : "Text");

  // ---- dragging on the picture

  function drag(e: PointerEvent, t: MemeText, mode: "move" | "wide" | "size") {
    if (e.button !== 0 || !frame || !size || !total) return;
    e.preventDefault();
    e.stopPropagation();
    selected = t.id;
    picked = null;
    const r = frame.getBoundingClientRect();
    const w = r.width;
    const h = (r.height * size.h) / total.h;
    const l = laid(t, size);
    const from = { x: t.x, y: (l.top + l.height / 2) / size.h, w: t.w, size: t.size };
    const middle = { x: r.left + from.x * w, y: r.bottom - h + from.y * h };
    const far = (ev: PointerEvent) => Math.max(8, Math.hypot(ev.clientX - middle.x, ev.clientY - middle.y));
    const start = far(e);
    let moved = false;
    const move = (ev: PointerEvent) => {
      if (!moved && Math.hypot(ev.clientX - e.clientX, ev.clientY - e.clientY) < 4) return;
      moved = true;
      const now = texts.find((k) => k.id === t.id);
      if (!now) return;
      now.anchor = "mid";
      now.y = from.y;
      if (mode === "move") {
        const x = from.x + (ev.clientX - e.clientX) / w;
        now.x = Math.abs(x - 0.5) < 0.015 ? 0.5 : clamp(x, 0, 1);
        now.y = clamp(from.y + (ev.clientY - e.clientY) / h, 0, 1);
      } else if (mode === "wide") {
        now.w = clamp((2 * Math.abs(ev.clientX - middle.x)) / w, 0.1, 1);
      } else {
        const k = far(ev) / start;
        now.size = clamp(from.size * k, 0.03, 0.6);
        now.w = clamp(from.w * k, 0.1, 1);
      }
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      if (!moved && mode === "move") focusText(t.id);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  // ---- saving

  async function save(copy: boolean) {
    if (!item || !size || !top || saving != null) return;
    if (!changed) return toast("Type some text or add a sticker first", "info");
    const from = id; // the prop is empty once the editor is closed
    video?.pause();
    saving = 0;
    try {
      const out = document.createElement("canvas");
      draw(out, size.w, size.h, bar, texts, 1, stickers);
      const url = out.toDataURL("image/png");
      if (!url.startsWith("data:image/png")) throw "this picture is too big to put text on";
      const made = await api.addText(from, url.slice(url.indexOf(",") + 1), size.w, size.h, top.height);
      const copied = copy && (await api.copyFiles([made]).then(() => true, (e) => (toast(String(e), "error"), false)));
      store.textId = null;
      await store.refreshAll();
      if (store.viewerId === from && store.indexOf(made) >= 0) store.viewerId = made;
      toast(copied ? "Saved as a new meme and copied" : "Saved as a new meme", "success", 8000, {
        label: "Undo",
        run: async () => {
          await api.trashItems([made]);
          if (store.viewerId === made) store.viewerId = from;
          await store.refreshAll();
        },
      });
    } catch (e) {
      saving = null;
      video?.play();
      toast(String(e), "error");
    }
  }

  async function close() {
    if (saving != null) return;
    if (changed && !(await confirm("Throw away this text?", "The original meme stays as it was.", { confirmLabel: "Throw away", danger: true }))) return;
    store.textId = null;
  }

  function onKey(e: KeyboardEvent) {
    const el = e.target as HTMLElement;
    if (pickingSticker || el?.closest?.(".dialog")) return;
    const ctrl = e.ctrlKey || e.metaKey;
    // Nothing behind the editor sees the keys; typing, Tab and so on work as usual.
    e.stopPropagation();
    if (saving == null) {
      if (e.key === "Escape") close();
      else if (ctrl && e.key === "Enter") save(true);
      else if (ctrl && e.key.toLowerCase() === "s") save(false);
      else if (e.key === "Delete" && picked != null && el?.tagName !== "TEXTAREA") removeSticker(picked);
      else if (e.key === "Delete" && selected != null && el?.tagName !== "TEXTAREA") remove(selected);
      else return;
    }
    e.preventDefault();
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="editor" role="dialog" aria-label="Add text">
  <div class="bar">
    <Icon name="type" />
    <span class="title">Add text</span>
    {#if item}<span class="faint name" title={displayName(item)}>{displayName(item)}</span>{/if}
    <div class="spacer"></div>
    <button class="ghost" onclick={close} disabled={saving != null}>Cancel</button>
    <button onclick={() => save(false)} disabled={!changed || saving != null} title="Add it to your memes; the original stays as it is (Ctrl+S)">Save</button>
    <button class="primary" onclick={() => save(true)} disabled={!changed || saving != null} title="Save it and copy it, ready to paste (Ctrl+Enter)"><Icon name="copy" />Save and copy</button>
  </div>

  <div class="main">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="stage" bind:this={stage} onpointerdown={() => ((selected = null), (picked = null))}>
      {#if item}
        <div class="frame" bind:this={frame} style:width="{fit.w}px" style:height="{fit.h}px">
          <div class="meme" style:height="{size && total ? (size.h / total.h) * 100 : 100}%">
            {#if item.kind === "video"}
              <!-- svelte-ignore a11y_media_has_caption -->
              <video bind:this={video} src={fileSrc(item.media_path)} autoplay loop muted playsinline onloadedmetadata={() => video && loaded(video.videoWidth, video.videoHeight)}></video>
            {:else}
              <img
                src={fileSrc(item.media_path)}
                alt=""
                draggable="false"
                onload={(e) => loaded((e.currentTarget as HTMLImageElement).naturalWidth, (e.currentTarget as HTMLImageElement).naturalHeight)}
                onerror={() => (toast("This picture can't be opened", "error"), (store.textId = null))}
              />
            {/if}
          </div>
          <canvas bind:this={canvas}></canvas>
          {#if size && total}
            <div class="texts" style:height="{(size.h / total.h) * 100}%">
              {#each stickers as s (s.id)}
                {@const at = laySticker(s, size.w, size.h)}
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div
                  class="box"
                  class:sel={picked === s.id}
                  style:left="{(at.left / size.w) * 100}%"
                  style:width="{(at.width / size.w) * 100}%"
                  style:top="{(at.top / size.h) * 100}%"
                  style:height="{(at.height / size.h) * 100}%"
                  onpointerdown={(e) => dragSticker(e, s, "move")}
                >
                  {#if picked === s.id}
                    <div class="h size" onpointerdown={(e) => dragSticker(e, s, "size")} title="Drag to make it bigger or smaller"></div>
                  {/if}
                </div>
              {/each}
              {#each texts as t (t.id)}
                {@const l = laid(t, size)}
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div
                  class="box"
                  class:sel={selected === t.id}
                  class:empty={!t.text.trim()}
                  style:left="{((l.cx - l.width / 2) / size.w) * 100}%"
                  style:width="{(l.width / size.w) * 100}%"
                  style:top="{(l.top / size.h) * 100}%"
                  style:height="{(l.height / size.h) * 100}%"
                  onpointerdown={(e) => drag(e, t, "move")}
                >
                  {#if !t.text.trim()}<span>{nameOf(t)}</span>{/if}
                  {#if selected === t.id}
                    <div class="h wide" onpointerdown={(e) => drag(e, t, "wide")} title="Drag to change how wide the lines are"></div>
                    <div class="h size" onpointerdown={(e) => drag(e, t, "size")} title="Drag to make it bigger or smaller"></div>
                  {/if}
                </div>
              {/each}
            </div>
          {/if}
        </div>
      {/if}
      {#if saving != null}
        <div class="saving">
          <div>Making the meme…{saving > 0 ? ` ${Math.round(saving * 100)}%` : ""}</div>
          <div class="meter"><div style="width: {saving * 100}%"></div></div>
        </div>
      {/if}
    </div>

    <aside class="panel">
      <section>
        <h4>Caption above</h4>
        <textarea bind:value={bar.text} rows="2" placeholder="Makes a bar above the picture" aria-label="Caption above" onfocus={() => (selected = null)} disabled={saving != null}></textarea>
        {#if bar.text.trim()}
          <div class="pills five">
            <button class="pill" class:on={!bar.dark} onclick={() => (bar.dark = false)}>White</button>
            <button class="pill" class:on={bar.dark} onclick={() => (bar.dark = true)}>Black</button>
            {#each BAR_SIZES as s (s.label)}
              <button class="pill" class:on={bar.size === s.v} onclick={() => (bar.size = s.v)} title="Letter size">{s.label}</button>
            {/each}
          </div>
        {/if}
      </section>
      <section>
        <h4>On the picture</h4>
        {#each texts as t (t.id)}
          <div class="row" class:sel={selected === t.id}>
            <textarea id="meme-text-{t.id}" bind:value={t.text} rows="1" placeholder={nameOf(t)} aria-label={nameOf(t)} onfocus={() => (selected = t.id)} disabled={saving != null}></textarea>
            <button class="ghost icon" onclick={() => remove(t.id)} title="Remove this text" aria-label="Remove this text"><Icon name="x" size={13} /></button>
          </div>
        {/each}
        <button class="ghost add" onclick={add}><Icon name="plus" size={14} />Another text</button>
        {#if sel}
          <div class="pills">
            {#each STYLES as s (s.s)}
              <button class="pill {s.s}" class:on={sel.style === s.s} onclick={() => sel && (sel.style = s.s)}>{s.label}</button>
            {/each}
          </div>
          <div class="colors">
            {#each COLORS as [c, name] (c)}
              <button class="color" class:on={sel.color === c} style:background={c} onclick={() => sel && (sel.color = c)} title={name} aria-label={name}></button>
            {/each}
          </div>
          <label class="slider">
            <span>Size</span>
            <input type="range" min="0.04" max="0.4" step="0.005" bind:value={sel.size} />
          </label>
        {/if}
      </section>
      <section>
        <h4>Stickers</h4>
        {#each stickers as s (s.id)}
          <div class="row sticker" class:sel={picked === s.id}>
            <button class="ghost name" onclick={() => ((picked = s.id), (selected = null))} title={s.name}>{s.name}</button>
            <button class="ghost icon" onclick={() => removeSticker(s.id)} title="Remove this sticker" aria-label="Remove this sticker"><Icon name="x" size={13} /></button>
          </div>
        {/each}
        <button class="ghost add" onclick={() => (pickingSticker = true)} disabled={saving != null || !size} title="Put another picture from your memes on top: drag it where it goes, its corner makes it bigger">
          <Icon name="sticker" size={14} />Add a picture on top…
        </button>
      </section>
      {#if item?.kind === "image"}
        <section>
          <h4>Template</h4>
          <div class="pills two">
            <button class="pill" onclick={() => keepTemplate(true)} disabled={saving != null} title="Keeps this picture as a blank meme to start from, with the texts where they are now (their words are not kept)">
              {isTemplate ? "Update layout" : "Keep as a template"}
            </button>
            {#if isTemplate}<button class="pill" onclick={() => keepTemplate(false)} disabled={saving != null}>Not a template</button>{/if}
          </div>
        </section>
      {/if}
    </aside>
  </div>
  <div class="hints faint">
    Drag a text or a sticker to move it, its corner to resize it · <kbd>Ctrl</kbd>+<kbd>Enter</kbd> save and copy · <kbd>Esc</kbd> close
  </div>
</div>

{#if pickingSticker}
  <MemePick title="Add a picture on top" kinds={["image"]} skip={[id]} onPick={addSticker} onClose={() => (pickingSticker = false)} />
{/if}

<style>
  .editor {
    --blue: var(--accent);
    position: fixed;
    inset: 0;
    z-index: 88;
    background: var(--bg);
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    user-select: none;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 14px;
    border-bottom: 1px solid var(--line);
  }
  .title {
    font-weight: 600;
  }
  .name {
    max-width: 34vw;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .main {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 290px;
    min-height: 0;
  }
  .stage {
    position: relative;
    display: grid;
    place-items: center;
    min-height: 0;
    min-width: 0;
    overflow: hidden;
  }
  .frame {
    position: relative;
  }
  .meme,
  .texts {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
  }
  .meme img,
  .meme video {
    display: block;
    width: 100%;
    height: 100%;
  }
  canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
  }
  .box {
    position: absolute;
    cursor: move;
    touch-action: none;
    border-radius: 3px;
  }
  .box:hover {
    outline: 1px dashed rgba(255, 255, 255, 0.6);
  }
  .box.empty {
    display: grid;
    place-items: center;
    outline: 1px dashed rgba(255, 255, 255, 0.45);
    background: rgba(0, 0, 0, 0.35);
    color: rgba(255, 255, 255, 0.8);
  }
  .box.sel {
    outline: 1px solid var(--blue);
  }
  .h {
    position: absolute;
    width: 22px;
    height: 22px;
    margin: -11px 0 0 -11px;
    left: 100%;
  }
  .h::after {
    content: "";
    position: absolute;
    inset: 5px;
    background: #fff;
    border: 2px solid var(--blue);
    border-radius: 50%;
  }
  .h.wide {
    top: 50%;
    cursor: ew-resize;
  }
  .h.wide::after {
    inset: 4px 8px;
    border-width: 1px;
    border-radius: 2px;
  }
  .h.size {
    top: 100%;
    cursor: nwse-resize;
  }
  .saving {
    position: absolute;
    inset: 0;
    display: grid;
    place-content: center;
    gap: 10px;
    background: rgba(0, 0, 0, 0.6);
    color: #fff;
    text-align: center;
    z-index: 5;
  }
  .meter {
    width: 320px;
    height: 6px;
    border-radius: 3px;
    background: var(--bg-3);
    overflow: hidden;
  }
  .meter div {
    height: 100%;
    background: var(--blue);
    transition: width 0.2s;
  }
  .panel {
    border-left: 1px solid var(--line);
    padding: 12px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  section {
    background: var(--bg-1);
    border-radius: 8px;
    padding: 10px 12px 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  h4 {
    margin: 0;
    font-size: 12px;
    font-weight: 500;
    color: var(--text-2);
  }
  textarea {
    resize: none;
    field-sizing: content;
    max-height: 140px;
    background: var(--bg);
    border-color: var(--line-strong);
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 4px;
    align-items: center;
  }
  .row.sel textarea {
    border-color: var(--blue);
  }
  .row .icon {
    padding: 5px;
  }
  .row.sticker .name {
    justify-content: flex-start;
    padding: 4px 8px;
    font-size: 12.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    display: block;
    text-align: left;
  }
  .row.sticker.sel .name {
    color: var(--accent-text);
  }
  .add {
    align-self: flex-start;
    padding: 4px 8px;
  }
  .pills {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 6px;
  }
  .pills.two {
    grid-template-columns: 1fr 1fr;
  }
  .pills.five {
    grid-template-columns: 2fr 2fr 1fr 1fr 1fr;
  }
  .pill {
    justify-content: center;
    padding: 6px 0;
    font-size: 12px;
    background: var(--bg);
    border: 1px solid var(--line-strong);
    border-radius: 6px;
  }
  .pill.classic {
    font-family: Impact, sans-serif;
    text-transform: uppercase;
  }
  .pill.clean {
    font-weight: 700;
  }
  .pill.on {
    background: var(--text);
    color: var(--bg);
    border-color: var(--text);
  }
  .colors {
    display: flex;
    gap: 8px;
  }
  .color {
    width: 24px;
    height: 24px;
    padding: 0;
    border-radius: 50%;
    border: 1px solid var(--line-strong);
  }
  .color.on {
    outline: 2px solid var(--blue);
    outline-offset: 2px;
  }
  .slider {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12px;
    color: var(--text-2);
  }
  .slider input {
    flex: 1;
    min-width: 0;
  }
  .hints {
    font-size: 12px;
    padding: 6px 22px 10px;
    text-align: center;
  }
</style>
