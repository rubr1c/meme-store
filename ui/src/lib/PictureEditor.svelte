<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import MemePick from "./MemePick.svelte";
  import { store, toast, confirm } from "./store.svelte";
  import { api, fileSrc, displayName, type ItemDetail, type ItemSummary } from "./api";
  import { FULL, basePicture, encode, flipBox, kept, layout, loadPicture, render, turnBox, turnBoxBack, turned, type Blur, type Box, type Part, type PictureEdit } from "./pictureEdit";

  // Crop, turn, blur and stitch pictures. Everything is drawn here (pictureEdit.ts), so what
  // you see is what gets saved. The result is a new meme (or takes the original's place).
  let { ids }: { ids: number[] } = $props();

  const RATIOS: { r: number | null; label: string }[] = [
    { r: null, label: "Free" },
    { r: 1, label: "1:1" },
    { r: 4 / 3, label: "4:3" },
    { r: 16 / 9, label: "16:9" },
    { r: 9 / 16, label: "9:16" },
  ];

  let item = $state<ItemDetail | null>(null);
  let edit = $state<PictureEdit>({ parts: [], across: false, blurs: [], fry: 0 });
  let stage = $state<HTMLDivElement>();
  let frame = $state<HTMLDivElement>();
  let canvas = $state<HTMLCanvasElement>();
  let room = $state({ w: 0, h: 0 });
  /** The part that Crop and Turn work on. */
  let current = $state(0);
  let cropping = $state(false);
  let ratio = $state<number | null>(null);
  /** Armed: the next drag on the picture draws an area. */
  let drawing = $state<"blur" | "pixel" | null>(null);
  let selected = $state<number | null>(null);
  let picking = $state(false);
  /** A sound to put under the picture: it is then saved as a video. */
  let tune = $state<{ id: number; name: string } | null>(null);
  let pickingSound = $state(false);
  let saving = $state(false);
  let nextKey = 1;

  let part = $derived(edit.parts.find((p) => p.key === current) ?? edit.parts[0]);
  let lay = $derived(edit.parts.length ? layout(edit) : null);
  /** What the stage shows: the result, or the whole of one picture while cropping it. */
  let shown = $derived(cropping && part ? turned(part) : lay ? { w: lay.w, h: lay.h } : null);
  let fit = $derived.by(() => {
    if (!shown || !room.w) return { w: 0, h: 0, k: 1 };
    const k = Math.min((room.w - 48) / shown.w, (room.h - 48) / shown.h, 4);
    return { w: shown.w * k, h: shown.h * k, k };
  });
  const whole = (b: Box) => b.x < 0.001 && b.y < 0.001 && b.w > 0.999 && b.h > 0.999;
  let edited = $derived(edit.parts.length > 1 || edit.blurs.length > 0 || edit.fry > 0 || edit.parts.some((p) => p.turn !== 0 || p.flip || !whole(p.crop)));
  let changed = $derived(edited || !!tune);

  // ---- undo

  type Snap = { parts: Part[]; across: boolean; blurs: Blur[]; fry: number };
  let past: Snap[] = [];
  let future: Snap[] = [];
  const copy = (): Snap => ({
    parts: edit.parts.map((p) => ({ ...p, crop: { ...p.crop } })),
    across: edit.across,
    blurs: edit.blurs.map((b) => ({ ...b })),
    fry: edit.fry,
  });
  function snapshot() {
    past.push(copy());
    if (past.length > 100) past.shift();
    future = [];
  }
  function restore(s: Snap) {
    edit = s;
    if (!edit.parts.some((p) => p.key === current)) current = edit.parts[0].key;
    if (!edit.blurs.some((b) => b.key === selected)) selected = null;
  }
  function undo() {
    const s = past.pop();
    if (!s) return;
    future.push(copy());
    restore(s);
  }
  function redo() {
    const s = future.pop();
    if (!s) return;
    past.push(copy());
    restore(s);
  }

  // ---- loading

  async function partOf(it: ItemSummary): Promise<Part> {
    const img = await loadPicture(fileSrc(it.media_path) ?? "");
    return { key: nextKey++, id: it.id, name: displayName(it), img, w: img.naturalWidth, h: img.naturalHeight, turn: 0, flip: false, crop: { ...FULL } };
  }
  onMount(() => {
    (async () => {
      try {
        const first = await api.getItem(ids[0]);
        const parts = [await partOf(first)];
        for (const id of ids.slice(1)) parts.push(await partOf(await api.getItem(id)));
        item = first;
        edit.parts = parts;
        current = parts[0].key;
      } catch (e) {
        toast(String(e instanceof Error ? e.message : e), "error");
        store.pictureIds = null;
      }
    })();
  });
  $effect(() => {
    if (!stage) return;
    const el = stage;
    const ro = new ResizeObserver(() => (room = { w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  });

  // ---- the preview

  let drawn = 0;
  $effect(() => {
    if (!canvas || !fit.w || !part) return;
    const mine = ++drawn;
    const target = canvas;
    const scale = Math.min(1, fit.k * devicePixelRatio);
    const put = (c: HTMLCanvasElement) => {
      if (mine !== drawn) return;
      target.width = c.width;
      target.height = c.height;
      target.getContext("2d")!.drawImage(c, 0, 0);
    };
    if (cropping) put(basePicture(part, edit.blurs, scale));
    else render(copy(), scale).then(put, () => {});
  });

  // ---- turning and cropping

  const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);
  function turn(right: boolean) {
    if (!part) return;
    snapshot();
    const f = right ? turnBox : turnBoxBack;
    part.turn = (part.turn + (right ? 1 : 3)) % 4;
    part.crop = f(part.crop);
    for (const b of edit.blurs) if (b.part === part.key) Object.assign(b, f(b));
    ratio = null;
  }
  function flip() {
    if (!part) return;
    snapshot();
    // A mirror of what is shown: with a quarter turn that is the other way round underneath.
    part.turn = (4 - part.turn) % 4;
    part.flip = !part.flip;
    part.crop = flipBox(part.crop);
    for (const b of edit.blurs) if (b.part === part.key) Object.assign(b, flipBox(b));
  }
  /** The crop's shape as width / height in 0..1 units of this picture. */
  function shape(): number | null {
    if (ratio == null || !part) return null;
    const t = turned(part);
    return (ratio * t.h) / t.w;
  }
  function pickRatio(r: number | null) {
    if (!part) return;
    snapshot();
    ratio = r;
    cropping = true;
    const n = shape();
    if (n == null) return;
    let w = 1;
    let h = w / n;
    if (h > 1) {
      h = 1;
      w = n;
    }
    const c = part.crop;
    part.crop = { w, h, x: clamp(c.x + c.w / 2 - w / 2, 0, 1 - w), y: clamp(c.y + c.h / 2 - h / 2, 0, 1 - h) };
  }
  function resetCrop() {
    if (!part) return;
    snapshot();
    part.crop = { ...FULL };
    ratio = null;
  }

  function drag(move: (ev: PointerEvent) => void, done?: (moved: boolean) => void) {
    let moved = false;
    const on = (ev: PointerEvent) => {
      moved = true;
      move(ev);
    };
    const up = () => {
      window.removeEventListener("pointermove", on);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      done?.(moved);
    };
    window.addEventListener("pointermove", on);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  /** Move or resize a box (0..1 of `r`); `n` keeps its shape. */
  function reshape(start: Box, mode: string, dx: number, dy: number, minW: number, minH: number, n: number | null): Box {
    if (mode === "move") return { ...start, x: clamp(start.x + dx, 0, 1 - start.w), y: clamp(start.y + dy, 0, 1 - start.h) };
    let L = start.x;
    let T = start.y;
    let R = start.x + start.w;
    let B = start.y + start.h;
    if (mode.includes("w")) L = clamp(L + dx, 0, R - minW);
    if (mode.includes("e")) R = clamp(R + dx, L + minW, 1);
    if (mode.includes("n")) T = clamp(T + dy, 0, B - minH);
    if (mode.includes("s")) B = clamp(B + dy, T + minH, 1);
    if (n == null) return { x: L, y: T, w: R - L, h: B - T };
    const hz = mode.includes("e") || mode.includes("w");
    const vt = mode.includes("n") || mode.includes("s");
    let w = R - L;
    let h = B - T;
    if (hz && !vt) h = w / n;
    else if (vt && !hz) w = h * n;
    else if (w / h > n) w = h * n;
    else h = w / n;
    const ax = mode.includes("w") ? R : mode.includes("e") ? L : start.x + start.w / 2;
    const ay = mode.includes("n") ? B : mode.includes("s") ? T : start.y + start.h / 2;
    const roomW = mode.includes("w") ? ax : mode.includes("e") ? 1 - ax : 2 * Math.min(ax, 1 - ax);
    const roomH = mode.includes("n") ? ay : mode.includes("s") ? 1 - ay : 2 * Math.min(ay, 1 - ay);
    const k = Math.min(1, roomW / w, roomH / h);
    w *= k;
    h *= k;
    return { w, h, x: mode.includes("w") ? ax - w : mode.includes("e") ? ax : ax - w / 2, y: mode.includes("n") ? ay - h : mode.includes("s") ? ay : ay - h / 2 };
  }

  function dragCrop(e: PointerEvent, mode: string) {
    if (e.button !== 0 || !frame || !part) return;
    e.stopPropagation();
    e.preventDefault();
    snapshot();
    const r = frame.getBoundingClientRect();
    const start = { ...part.crop };
    const key = part.key;
    const n = shape();
    drag(
      (ev) => {
        const p = edit.parts.find((x) => x.key === key);
        if (p) p.crop = reshape(start, mode, (ev.clientX - e.clientX) / r.width, (ev.clientY - e.clientY) / r.height, 24 / r.width, 24 / r.height, n);
      },
      (moved) => !moved && past.pop(),
    );
  }

  // ---- blurred areas

  /** Start a new area where the pointer went down on a part of the result. */
  function startArea(e: PointerEvent, p: Part) {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    current = p.key;
    if (!drawing) return void (selected = null);
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const c = p.crop;
    const at = (ev: PointerEvent) => ({
      x: clamp(c.x + ((ev.clientX - r.left) / r.width) * c.w, c.x, c.x + c.w),
      y: clamp(c.y + ((ev.clientY - r.top) / r.height) * c.h, c.y, c.y + c.h),
    });
    const from = at(e);
    snapshot();
    const b: Blur = { key: nextKey++, part: p.key, pixel: drawing === "pixel", x: from.x, y: from.y, w: 0, h: 0 };
    edit.blurs.push(b);
    selected = b.key;
    drag(
      (ev) => {
        const to = at(ev);
        const now = edit.blurs.find((x) => x.key === b.key);
        if (now) Object.assign(now, { x: Math.min(from.x, to.x), y: Math.min(from.y, to.y), w: Math.abs(to.x - from.x), h: Math.abs(to.y - from.y) });
      },
      () => {
        const now = edit.blurs.find((x) => x.key === b.key);
        // A click without a drag draws nothing.
        if (now && (now.w * r.width) / c.w < 6 && (now.h * r.height) / c.h < 6) {
          edit.blurs = edit.blurs.filter((x) => x.key !== b.key);
          selected = null;
          past.pop();
        }
      },
    );
  }
  function dragArea(e: PointerEvent, b: Blur, p: Part, mode: string) {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    selected = b.key;
    current = p.key;
    const host = (e.currentTarget as HTMLElement).closest(".part") as HTMLElement;
    const r = host.getBoundingClientRect();
    const start = { x: b.x, y: b.y, w: b.w, h: b.h };
    snapshot();
    drag(
      (ev) => {
        const now = edit.blurs.find((x) => x.key === b.key);
        // The part's box on screen shows only the kept part: scale movements to the whole picture.
        const dx = ((ev.clientX - e.clientX) / r.width) * p.crop.w;
        const dy = ((ev.clientY - e.clientY) / r.height) * p.crop.h;
        if (now) Object.assign(now, reshape(start, mode, dx, dy, (10 / r.width) * p.crop.w, (10 / r.height) * p.crop.h, null));
      },
      (moved) => !moved && past.pop(),
    );
  }
  function removeArea(key: number) {
    snapshot();
    edit.blurs = edit.blurs.filter((b) => b.key !== key);
    selected = null;
  }

  // ---- stitching

  async function addPicture(it: ItemSummary) {
    picking = false;
    try {
      const p = await partOf(it);
      snapshot();
      edit.parts.push(p);
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), "error");
    }
  }
  function removePart(key: number) {
    if (edit.parts.length < 2) return;
    snapshot();
    edit.parts = edit.parts.filter((p) => p.key !== key);
    edit.blurs = edit.blurs.filter((b) => b.part !== key);
    if (current === key) current = edit.parts[0].key;
    cropping = false;
  }
  function movePart(i: number, by: number) {
    const j = i + by;
    if (j < 0 || j >= edit.parts.length) return;
    snapshot();
    const list = [...edit.parts];
    [list[i], list[j]] = [list[j], list[i]];
    edit.parts = list;
  }

  // ---- saving

  async function save(replace: boolean) {
    if (!item || saving) return;
    if (!changed) return toast("Nothing changed yet", "info");
    const from = ids[0]; // the prop is empty once the editor is closed (Undo)
    saving = true;
    try {
      const jpeg = edit.fry > 0 || /^jpe?g$/i.test(item.ext);
      // With only a sound added, the picture's own file is used as it is.
      const { data, ext } = edited || !tune ? await encode(await render(copy(), 1), jpeg) : { data: null, ext: "" };
      if (tune) {
        const made = await api.pictureWithSound(from, data, tune.id);
        store.pictureIds = null;
        await store.refreshAll();
        toast("Saved as a new video with the sound.", "success", 8000, {
          label: "Undo",
          run: async () => {
            await api.trashItems([made]);
            await store.refreshAll();
          },
        });
        return;
      }
      const made = await api.addPicture(from, data!, ext, replace);
      if (store.viewerId === from && replace) store.viewerId = made;
      store.pictureIds = null;
      await store.refreshAll();
      toast(replace ? "Saved the edit." : "Saved as a new meme.", "success", 8000, {
        label: "Undo",
        run: async () => {
          if (replace) await api.restoreItems([from]);
          await api.trashItems([made]);
          if (store.viewerId === made) store.viewerId = replace ? from : null;
          await store.refreshAll();
        },
      });
    } catch (e) {
      saving = false;
      toast(String(e instanceof Error ? e.message : e), "error");
    }
  }

  async function close() {
    if (saving) return;
    if (changed && !(await confirm("Throw away this edit?", "The picture stays as it was.", { confirmLabel: "Throw away", danger: true }))) return;
    store.pictureIds = null;
  }

  function onKey(e: KeyboardEvent) {
    const el = e.target as HTMLElement;
    if (picking || pickingSound || el?.closest?.(".dialog")) return;
    const ctrl = e.ctrlKey || e.metaKey;
    const k = e.key.toLowerCase();
    e.stopPropagation();
    if (saving) return e.preventDefault();
    if (e.key === "Escape") {
      if (cropping) cropping = false;
      else if (drawing) drawing = null;
      else if (selected != null) selected = null;
      else close();
    } else if (e.key === "Enter" && cropping) cropping = false;
    else if ((e.key === "Delete" || e.key === "Backspace") && selected != null && el?.tagName !== "INPUT") removeArea(selected);
    else if (ctrl && k === "z" && !e.shiftKey) undo();
    else if (ctrl && (k === "y" || (k === "z" && e.shiftKey))) redo();
    else if (ctrl && k === "s") save(e.shiftKey);
    else if (ctrl || el?.tagName === "INPUT") return;
    else if (k === "c") cropping = !cropping;
    else if (k === "b") drawing = drawing === "blur" ? null : ((cropping = false), "blur");
    else if (k === "p") drawing = drawing === "pixel" ? null : ((cropping = false), "pixel");
    else if (k === "r") turn(!e.shiftKey);
    else return;
    e.preventDefault();
  }
  const arm = (kind: "blur" | "pixel") => {
    cropping = false;
    drawing = drawing === kind ? null : kind;
  };
  const pct = (v: number) => `${v * 100}%`;
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="editor" role="dialog" aria-label="Edit picture">
  <div class="bar">
    <Icon name="crop" />
    <span class="title">Edit picture</span>
    {#if item}<span class="faint name" title={displayName(item)}>{displayName(item)}</span>{/if}
    <button class="ghost icon" onclick={undo} disabled={saving} title="Undo (Ctrl+Z)" aria-label="Undo"><Icon name="undo" /></button>
    <button class="ghost icon" onclick={redo} disabled={saving} title="Redo (Ctrl+Y)" aria-label="Redo"><Icon name="redo" /></button>
    <div class="spacer"></div>
    {#if lay}<span class="faint mono dims">{lay.w} × {lay.h}</span>{/if}
    <button class="ghost" onclick={close} disabled={saving}>Cancel</button>
    <button onclick={() => save(true)} disabled={!changed || saving || !!tune} title={tune ? "With a sound it becomes a video, which is always a new meme" : "Put the edit in the picture's place; the original goes to the trash (Ctrl+Shift+S)"}>Replace original</button>
    <button class="primary" onclick={() => save(false)} disabled={!changed || saving} title="Keep the original and add the edit as a new meme (Ctrl+S)"><Icon name="check" />{tune ? "Save as a video" : "Save as new"}</button>
  </div>

  <div class="main">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="stage" bind:this={stage} class:drawing={drawing && !cropping} onpointerdown={() => (selected = null)}>
      {#if part && lay}
        <div class="frame" bind:this={frame} style:width="{fit.w}px" style:height="{fit.h}px">
          <canvas bind:this={canvas}></canvas>
          {#if cropping}
            <div class="dim"><div style:left={pct(part.crop.x)} style:top={pct(part.crop.y)} style:width={pct(part.crop.w)} style:height={pct(part.crop.h)}></div></div>
            <div class="crop" style:left={pct(part.crop.x)} style:top={pct(part.crop.y)} style:width={pct(part.crop.w)} style:height={pct(part.crop.h)}>
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="move" onpointerdown={(e) => dragCrop(e, "move")}></div>
              {#each ["nw", "n", "ne", "e", "se", "s", "sw", "w"] as h (h)}
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div class="h {h}" onpointerdown={(e) => dragCrop(e, h)} title="Drag to crop"></div>
              {/each}
              <span class="size mono">{Math.round(kept(part).w)} × {Math.round(kept(part).h)}</span>
            </div>
          {:else}
            {#each edit.parts as p, i (p.key)}
              {@const r = lay.rects[i]}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div
                class="part"
                class:on={edit.parts.length > 1 && p.key === current}
                style:left={pct(r.x / lay.w)}
                style:top={pct(r.y / lay.h)}
                style:width={pct(r.w / lay.w)}
                style:height={pct(r.h / lay.h)}
                onpointerdown={(e) => startArea(e, p)}
              >
                {#each edit.blurs.filter((b) => b.part === p.key) as b (b.key)}
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <div
                    class="area"
                    class:sel={selected === b.key}
                    style:left={pct((b.x - p.crop.x) / p.crop.w)}
                    style:top={pct((b.y - p.crop.y) / p.crop.h)}
                    style:width={pct(b.w / p.crop.w)}
                    style:height={pct(b.h / p.crop.h)}
                    onpointerdown={(e) => dragArea(e, b, p, "move")}
                  >
                    {#if selected === b.key}
                      {#each ["nw", "ne", "se", "sw"] as h (h)}
                        <div class="h {h}" onpointerdown={(e) => dragArea(e, b, p, h)}></div>
                      {/each}
                    {/if}
                  </div>
                {/each}
              </div>
            {/each}
          {/if}
        </div>
      {/if}
      {#if saving}<div class="saving">Saving the picture…</div>{/if}
    </div>

    <aside class="panel">
      <section>
        <h4>Crop and turn{edit.parts.length > 1 && part ? `: ${part.name}` : ""}</h4>
        <div class="pills two">
          <button class="pill" class:on={cropping} onclick={() => ((cropping = !cropping), (drawing = null))} title="Drag the corners to crop (C)"><Icon name="crop" size={14} />{cropping ? "Done" : "Crop"}</button>
          <button class="pill" onclick={resetCrop} disabled={!part || whole(part.crop)}>Whole picture</button>
        </div>
        <div class="pills five">
          {#each RATIOS as r (r.label)}
            <button class="pill" class:on={cropping && ratio === r.r} onclick={() => pickRatio(r.r)} title={r.r == null ? "Any shape" : `Crop to ${r.label}`}>{r.label}</button>
          {/each}
        </div>
        <div class="pills three">
          <button class="pill" onclick={() => turn(false)} title="Turn left (Shift+R)"><Icon name="undo" size={14} />Left</button>
          <button class="pill" onclick={() => turn(true)} title="Turn right (R)"><Icon name="redo" size={14} />Right</button>
          <button class="pill" onclick={flip} title="Mirror it"><Icon name="split" size={14} />Mirror</button>
        </div>
      </section>

      <section>
        <h4>Hide something</h4>
        <div class="pills two">
          <button class="pill" class:on={drawing === "blur"} onclick={() => arm("blur")} title="Then drag over what to blur (B)">Blur</button>
          <button class="pill" class:on={drawing === "pixel"} onclick={() => arm("pixel")} title="Then drag over what to pixelate (P)">Pixelate</button>
        </div>
        <p class="note faint">
          {#if drawing}Drag over the part to hide. <kbd>Esc</kbd> when done.
          {:else if selected != null}Drag it to move it, a corner to resize it, <kbd>Del</kbd> removes it.
          {:else if edit.blurs.length}{edit.blurs.length} {edit.blurs.length === 1 ? "area" : "areas"} hidden. Click one to change it.
          {:else}Names, faces, anything that shouldn't be seen.{/if}
        </p>
      </section>

      <section>
        <h4>Stitch pictures together</h4>
        {#if edit.parts.length > 1}
          <div class="pills two">
            <button class="pill" class:on={!edit.across} onclick={() => (snapshot(), (edit.across = false))}>One under the other</button>
            <button class="pill" class:on={edit.across} onclick={() => (snapshot(), (edit.across = true))}>Side by side</button>
          </div>
          {#each edit.parts as p, i (p.key)}
            <div class="row" class:sel={p.key === current}>
              <button class="ghost pick" onclick={() => (current = p.key)} title="Crop and turn work on this picture">{i + 1}. {p.name}</button>
              <button class="ghost icon up" onclick={() => movePart(i, -1)} disabled={i === 0} title="Earlier" aria-label="Move earlier"><Icon name="chevron" size={13} /></button>
              <button class="ghost icon down" onclick={() => movePart(i, 1)} disabled={i === edit.parts.length - 1} title="Later" aria-label="Move later"><Icon name="chevron" size={13} /></button>
              <button class="ghost icon" onclick={() => removePart(p.key)} title="Take it out" aria-label="Take it out"><Icon name="x" size={13} /></button>
            </div>
          {/each}
        {/if}
        <button class="ghost add" onclick={() => (picking = true)}><Icon name="plus" size={14} />Add a picture</button>
      </section>

      <section>
        <h4>Deep-fry</h4>
        <label class="slider">
          <input type="range" min="0" max="1" step="0.05" value={edit.fry} onpointerdown={snapshot} oninput={(e) => (edit.fry = +e.currentTarget.value)} aria-label="Deep-fry" />
          <span class="mono">{edit.fry ? `${Math.round(edit.fry * 100)}%` : "Off"}</span>
        </label>
      </section>

      <section>
        <h4>Sound</h4>
        {#if tune}
          <div class="tune">
            <Icon name="music" size={14} /><span title={tune.name}>{tune.name}</span>
            <button class="ghost icon" onclick={() => (tune = null)} title="Remove the sound" aria-label="Remove the sound"><Icon name="x" size={14} /></button>
          </div>
          <p class="faint tip">It is saved as a video that shows the picture for as long as the sound plays.</p>
        {:else}
          <button class="ghost add" onclick={() => (pickingSound = true)} title="Put a sound from your memes under the picture: that makes a video"><Icon name="music" size={14} />Add a sound…</button>
        {/if}
      </section>
    </aside>
  </div>
  <div class="hints faint">
    <kbd>C</kbd> crop · <kbd>B</kbd> blur · <kbd>P</kbd> pixelate · <kbd>R</kbd> turn · <kbd>Ctrl</kbd>+<kbd>Z</kbd> undo · <kbd>Ctrl</kbd>+<kbd>S</kbd> save as new
  </div>
</div>

{#if picking}
  <MemePick title="Add a picture" kinds={["image"]} skip={[]} onPick={addPicture} onClose={() => (picking = false)} />
{/if}
{#if pickingSound}
  <MemePick
    title="Add a sound"
    kinds={["audio", "video"]}
    onPick={(it) => {
      pickingSound = false;
      tune = { id: it.id, name: displayName(it) };
    }}
    onClose={() => (pickingSound = false)}
  />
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
    max-width: 30vw;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .dims {
    font-size: 12px;
    margin-right: 6px;
  }
  .main {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 300px;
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
  .stage.drawing .part {
    cursor: crosshair;
  }
  .frame {
    position: relative;
    /* A see-through picture shows on a checkerboard. */
    background: repeating-conic-gradient(#3a3a3a 0% 25%, #2c2c2c 0% 50%) 0 0 / 16px 16px;
  }
  canvas {
    display: block;
    width: 100%;
    height: 100%;
  }
  .part {
    position: absolute;
    overflow: hidden;
  }
  .part.on {
    outline: 1px dashed rgba(255, 255, 255, 0.5);
    outline-offset: -1px;
  }
  .area {
    position: absolute;
    cursor: move;
    outline: 1px dashed rgba(255, 255, 255, 0.55);
    touch-action: none;
  }
  .area.sel {
    outline: 1px solid var(--blue);
  }
  .crop {
    position: absolute;
    outline: 1px solid var(--blue);
  }
  .dim {
    position: absolute;
    inset: 0;
    overflow: hidden;
    pointer-events: none;
  }
  .dim div {
    position: absolute;
    box-shadow: 0 0 0 9999px rgba(0, 0, 0, 0.72);
  }
  .move {
    position: absolute;
    inset: 0;
    cursor: move;
  }
  .size {
    position: absolute;
    left: 6px;
    bottom: 6px;
    font-size: 11px;
    padding: 1px 5px;
    border-radius: 3px;
    background: rgba(0, 0, 0, 0.6);
    color: #fff;
    pointer-events: none;
  }
  .h {
    position: absolute;
    width: 20px;
    height: 20px;
    margin: -10px 0 0 -10px;
    z-index: 1;
    touch-action: none;
  }
  .h::after {
    content: "";
    position: absolute;
    inset: 4px;
    background: #fff;
    border: 2px solid var(--blue);
    border-radius: 50%;
  }
  .h.n,
  .h.s {
    left: 50%;
    cursor: ns-resize;
  }
  .h.e,
  .h.w {
    top: 50%;
    cursor: ew-resize;
  }
  .h.n::after,
  .h.s::after {
    inset: 7px 3px;
    border-radius: 2px;
    border-width: 1px;
  }
  .h.e::after,
  .h.w::after {
    inset: 3px 7px;
    border-radius: 2px;
    border-width: 1px;
  }
  .h.n,
  .h.ne,
  .h.nw {
    top: 0;
  }
  .h.s,
  .h.se,
  .h.sw {
    top: 100%;
  }
  .h.w,
  .h.nw,
  .h.sw {
    left: 0;
  }
  .h.e,
  .h.ne,
  .h.se {
    left: 100%;
  }
  .h.nw,
  .h.se {
    cursor: nwse-resize;
  }
  .h.ne,
  .h.sw {
    cursor: nesw-resize;
  }
  .saving {
    position: absolute;
    inset: 0;
    display: grid;
    place-content: center;
    background: rgba(0, 0, 0, 0.6);
    color: #fff;
    z-index: 5;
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
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pills {
    display: grid;
    gap: 6px;
  }
  .pills.two {
    grid-template-columns: 1fr 1fr;
  }
  .pills.three {
    grid-template-columns: repeat(3, 1fr);
  }
  .pills.five {
    grid-template-columns: repeat(5, 1fr);
  }
  .pill {
    justify-content: center;
    padding: 6px 0;
    font-size: 12px;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: 6px;
    gap: 4px;
  }
  .pill.on {
    background: var(--text);
    color: var(--bg);
    border-color: var(--text);
  }
  .note {
    margin: 0;
    font-size: 12px;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto auto;
    align-items: center;
    border-radius: 6px;
  }
  .row.sel {
    background: var(--bg-2);
  }
  .row .pick {
    justify-content: flex-start;
    overflow: hidden;
    text-overflow: ellipsis;
    padding: 4px 8px;
    display: block;
    text-align: left;
  }
  .row .icon {
    padding: 5px;
  }
  .row .up :global(svg) {
    transform: rotate(-90deg);
  }
  .row .down :global(svg) {
    transform: rotate(90deg);
  }
  .add {
    align-self: flex-start;
    padding: 4px 8px;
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
  .slider span {
    width: 34px;
    text-align: right;
  }
  .hints {
    font-size: 12px;
    padding: 6px 22px 10px;
    text-align: center;
  }
  .tune {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
  }
  .tune span {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tip {
    margin: 8px 0 0;
    font-size: 12px;
    line-height: 1.4;
  }
</style>
