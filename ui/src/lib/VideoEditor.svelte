<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./Icon.svelte";
  import { store, toast, confirm } from "./store.svelte";
  import { api, fileSrc, displayName, type ItemDetail } from "./api";

  // A small clip editor in the style of Medal / CapCut. The video is a clip on the timeline:
  // drag its ends to trim, split it at the playhead (S) and delete clips (Del); the rest closes
  // up. Crop with the handles on the picture; speed and sound in the side panel. Nothing is
  // written until Save: ffmpeg then renders the clips (see crates/media/src/edit.rs). A GIF plays
  // here as an MP4 made from it, but the edit is cut from the GIF itself (gifedit.rs).
  let { id }: { id: number } = $props();

  type Clip = { a: number; b: number };
  type Box = { x: number; y: number; w: number; h: number };
  const FRAME = 1 / 30;
  const MIN = 0.1;
  const SNAP_PX = 8;
  const FULL: Box = { x: 0, y: 0, w: 1, h: 1 };
  const RATIOS: { label: string; r: number | "orig" | null }[] = [
    { label: "Free", r: null },
    { label: "Original", r: "orig" },
    { label: "Square", r: 1 },
    { label: "9:16", r: 9 / 16 },
    { label: "16:9", r: 16 / 9 },
    { label: "4:5", r: 4 / 5 },
  ];
  const SPEEDS = [0.5, 1, 1.5, 2, 3, 4];

  let item = $state<ItemDetail | null>(null);
  let video = $state<HTMLVideoElement>();
  let stage = $state<HTMLDivElement>();
  let frame = $state<HTMLDivElement>();
  let scroller = $state<HTMLDivElement>();
  let strip = $state<string | null>(null);
  /** What the player shows (for a GIF it is made first). */
  let src = $state<string | undefined>();
  let dur = $state(0);
  let vw = $state(0);
  let vh = $state(0);
  let fit = $state({ w: 0, h: 0 });
  let baseW = $state(800);
  let zoom = $state(1);
  let clips = $state<Clip[]>([]);
  /** The clip the playhead is in, and the playhead (seconds into the edit). */
  let cur = $state(0);
  let T = $state(0);
  let playing = $state(false);
  let selected = $state<number | null>(null);
  let mute = $state(false);
  let speed = $state(1);
  let crop = $state<Box>({ ...FULL });
  let ratio = $state<number | "orig" | null>(null);
  /** While dragging a clip's left end: how far (px) the clips from `i` on are pushed, so the
   *  end stays under the pointer; the gap closes when you let go. */
  let shift = $state<{ i: number; px: number } | null>(null);
  let hover = $state<number | null>(null);
  let saving = $state<number | null>(null);
  let past: string[] = [];
  let future: string[] = [];

  let gif = $derived(item?.kind === "gif");
  let what = $derived(gif ? "GIF" : "video");
  let starts = $derived.by(() => {
    const out: number[] = [];
    let s = 0;
    for (const c of clips) {
      out.push(s);
      s += c.b - c.a;
    }
    return out;
  });
  let total = $derived(clips.reduce((s, c) => s + c.b - c.a, 0));
  let pps = $derived(dur ? (baseW * zoom) / dur : 100);
  let laneW = $derived(Math.max(total, dur) * pps);
  let cropped = $derived(crop.x > 0.001 || crop.y > 0.001 || crop.w < 0.999 || crop.h < 0.999);
  let cropPx = $derived({ w: Math.round((crop.w * vw) / 2) * 2, h: Math.round((crop.h * vh) / 2) * 2 });
  let changed = $derived(
    mute || cropped || speed !== 1 || clips.length !== 1 || (clips[0] && (clips[0].a > 0.01 || clips[0].b < dur - 0.01)),
  );

  onMount(() => {
    (async () => {
      const d = await api.getItem(id);
      item = d;
      src = fileSrc(d.kind === "gif" ? await api.editSource(id) : d.media_path);
      const p = await api.videoStrip(id).catch(() => null);
      strip = p ? (fileSrc(p) ?? null) : null;
    })().catch((e) => {
      toast(String(e), "error");
      store.editId = null;
    });
    const un = listen<{ id: number; progress: number }>("edit-progress", (e) => {
      if (e.payload.id === id && saving != null) saving = e.payload.progress;
    });
    return () => {
      un.then((f) => f());
    };
  });

  $effect(() => {
    if (!stage) return;
    const ro = new ResizeObserver(() => measure());
    ro.observe(stage);
    return () => ro.disconnect();
  });
  $effect(() => {
    if (!scroller) return;
    const ro = new ResizeObserver(() => scroller && (baseW = Math.max(200, scroller.clientWidth - 44)));
    ro.observe(scroller);
    return () => ro.disconnect();
  });
  $effect(() => {
    if (video) video.playbackRate = speed;
  });
  function measure() {
    if (!stage || !vw || !vh) return;
    const r = stage.getBoundingClientRect();
    const s = Math.min((r.width - 40) / vw, (r.height - 40) / vh);
    fit = { w: Math.max(0, vw * s), h: Math.max(0, vh * s) };
  }
  function loaded() {
    if (!video) return;
    vw = video.videoWidth;
    vh = video.videoHeight;
    dur = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : (item?.duration_ms ?? 0) / 1000;
    if (!clips.length) clips = [{ a: 0, b: dur }];
    video.playbackRate = speed;
    measure();
  }

  const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

  // ---- history

  const snap = () => JSON.stringify({ clips, mute, speed, crop, ratio });
  function snapshot() {
    past.push(snap());
    if (past.length > 100) past.shift();
    future = [];
  }
  function restoreFrom(from: string[], to: string[]) {
    const s = from.pop();
    if (!s) return;
    to.push(snap());
    ({ clips, mute, speed, crop, ratio } = JSON.parse(s));
    selected = null;
    seek(Math.min(T, total));
  }
  const undo = () => restoreFrom(past, future);
  const redo = () => restoreFrom(future, past);

  // ---- playhead

  function clipAt(x: number) {
    for (let i = clips.length - 1; i >= 0; i--) if (x >= starts[i] - 1e-6) return i;
    return 0;
  }
  /** Move the playhead to `x` seconds into the edit. */
  function seek(x: number) {
    T = clamp(x, 0, total);
    cur = clipAt(Math.min(T, total - 1e-3));
    const c = clips[cur];
    if (video && c) video.currentTime = clamp(c.a + (T - starts[cur]), c.a, c.b);
  }
  /** The time in the original video under the playhead. */
  const srcNow = () => (clips[cur] ? clips[cur].a + (T - starts[cur]) : 0);

  function togglePlay() {
    if (!video) return;
    if (!video.paused) return video.pause();
    if (T >= total - 0.03) seek(0);
    video.play();
  }
  /** While playing: go from clip to clip, stop at the end, keep the playhead in view. */
  function follow() {
    if (!video || video.paused) return;
    const c = clips[cur];
    if (!c) return;
    const s = video.currentTime;
    if (s >= c.b - 0.015) {
      if (cur < clips.length - 1) {
        cur++;
        video.currentTime = clips[cur].a;
        T = starts[cur];
      } else {
        video.pause();
        T = total;
      }
    } else if (s < c.a - 0.15) video.currentTime = c.a;
    else T = starts[cur] + (s - c.a);
    if (scroller && zoom > 1) {
      const x = T * pps;
      if (x < scroller.scrollLeft || x > scroller.scrollLeft + scroller.clientWidth - 60) scroller.scrollLeft = x - 60;
    }
  }
  $effect(() => {
    if (!playing) return;
    let raf = 0;
    const loop = () => {
      follow();
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  });

  // ---- editing

  function split() {
    const i = clipAt(Math.min(T, total - 1e-3));
    const c = clips[i];
    const s = srcNow();
    if (!c || s - c.a < MIN || c.b - s < MIN) return toast("Move the playhead inside a clip to split it", "info");
    snapshot();
    clips = [...clips.slice(0, i), { a: c.a, b: s }, { a: s, b: c.b }, ...clips.slice(i + 1)];
    selected = i + 1;
  }
  function remove() {
    const i = selected ?? clipAt(Math.min(T, total - 1e-3));
    if (clips.length <= 1) return toast("That's the only clip: drag its ends to trim it, or split it first (S)", "info");
    snapshot();
    const at = starts[i];
    clips = clips.filter((_, j) => j !== i);
    selected = null;
    seek(Math.min(at, total));
  }
  /** Q / W: trim the clip under the playhead up to it (Q: the part before, W: after). */
  function trimTo(side: "before" | "after") {
    const i = clipAt(Math.min(T, total - 1e-3));
    const c = clips[i];
    const s = srcNow();
    if (!c || s - c.a < MIN || c.b - s < MIN) return;
    snapshot();
    clips = clips.map((k, j) => (j !== i ? k : side === "before" ? { a: s, b: k.b } : { a: k.a, b: s }));
    seek(side === "before" ? starts[i] : starts[i] + (s - c.a));
  }
  function toggleMute() {
    if (gif) return;
    snapshot();
    mute = !mute;
  }
  function setSpeed(s: number) {
    if (s === speed) return;
    snapshot();
    speed = s;
  }

  // ---- timeline pointer handling

  function xAt(e: PointerEvent | MouseEvent) {
    const lane = scroller!.querySelector(".lane")!.getBoundingClientRect();
    return e.clientX - lane.left;
  }
  function drag(onMove: (e: PointerEvent) => void, onUp?: (moved: boolean) => void) {
    let moved = false;
    const move = (e: PointerEvent) => {
      moved = true;
      onMove(e);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      onUp?.(moved);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }
  /** Click or drag on the ruler / empty timeline: move the playhead. */
  function scrub(e: PointerEvent, select: number | null = null) {
    if (e.button !== 0 || !dur) return;
    e.preventDefault();
    selected = select;
    video?.pause();
    seek(xAt(e) / pps);
    drag((ev) => seek(xAt(ev) / pps));
  }
  /** Drag a clip's end. `side` a = its start, b = its end. */
  function trimDrag(e: PointerEvent, i: number, side: "a" | "b") {
    if (e.button !== 0) return;
    e.stopPropagation();
    e.preventDefault();
    video?.pause();
    snapshot();
    selected = i;
    const c0 = { ...clips[i] };
    const x0 = e.clientX;
    const playX = T * pps;
    drag(
      (ev) => {
        let d = (ev.clientX - x0) / pps;
        if (side === "b") {
          // Snap the end onto the playhead.
          const edge = (starts[i] + (c0.b - c0.a) + d) * pps;
          if (Math.abs(edge - playX) < SNAP_PX) d = T - starts[i] - (c0.b - c0.a);
          const b = clamp(c0.b + d, c0.a + MIN, dur);
          clips[i] = { a: c0.a, b };
          if (video) video.currentTime = b - 0.001;
        } else {
          const edge = (starts[i] + d) * pps;
          if (Math.abs(edge - playX) < SNAP_PX) d = T - starts[i];
          const a = clamp(c0.a + d, 0, c0.b - MIN);
          clips[i] = { a, b: c0.b };
          shift = { i, px: (a - c0.a) * pps };
          if (video) video.currentTime = a;
        }
      },
      (moved) => {
        shift = null;
        if (!moved) past.pop();
        seek(side === "a" ? starts[i] : starts[i] + clips[i].b - clips[i].a);
      },
    );
  }
  async function setZoom(z: number, anchorPx?: number) {
    if (!scroller) return;
    const px = anchorPx ?? scroller.clientWidth / 2;
    const at = (scroller.scrollLeft + px - 22) / pps;
    zoom = clamp(z, 1, 50);
    await tick();
    scroller.scrollLeft = at * pps - px + 22;
  }
  function onWheel(e: WheelEvent) {
    if (!scroller) return;
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      setZoom(zoom * (e.deltaY < 0 ? 1.25 : 0.8), e.clientX - scroller.getBoundingClientRect().left);
    } else if (zoom > 1 && Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      e.preventDefault();
      scroller.scrollLeft += e.deltaY;
    }
  }
  let ticks = $derived.by(() => {
    const span = Math.max(total, dur);
    if (!span) return { major: [] as number[], minor: [] as number[] };
    const step = [0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300].find((s) => s * pps >= 80) ?? 600;
    const major: number[] = [];
    const minor: number[] = [];
    for (let i = 0; i * step <= span + 1e-6; i++) {
      major.push(i * step);
      for (let j = 1; j < 5; j++) if ((i + j / 5) * step < span) minor.push((i + j / 5) * step);
    }
    return { major, minor };
  });
  const clipLeft = (i: number) => starts[i] * pps + (shift && i >= shift.i ? shift.px : 0);

  // ---- crop

  function shape(): number | null {
    if (ratio == null || !vw || !vh) return null;
    const r = ratio === "orig" ? vw / vh : ratio;
    return (r * vh) / vw;
  }
  function pickRatio(r: number | "orig" | null) {
    snapshot();
    ratio = r;
    const n = shape();
    if (n == null) return;
    let w = 1;
    let h = w / n;
    if (h > 1) {
      h = 1;
      w = n;
    }
    const cx = crop.x + crop.w / 2;
    const cy = crop.y + crop.h / 2;
    crop = { w, h, x: clamp(cx - w / 2, 0, 1 - w), y: clamp(cy - h / 2, 0, 1 - h) };
  }
  function resetCrop() {
    snapshot();
    crop = { ...FULL };
    ratio = null;
  }
  function dragCrop(e: PointerEvent, mode: string) {
    if (e.button !== 0 || !frame) return;
    e.stopPropagation();
    e.preventDefault();
    snapshot();
    const r = frame.getBoundingClientRect();
    const start = { ...crop };
    const px = e.clientX;
    const py = e.clientY;
    const minW = 40 / r.width;
    const minH = 40 / r.height;
    const n = shape();
    drag(
      (ev) => {
        const dx = (ev.clientX - px) / r.width;
        const dy = (ev.clientY - py) / r.height;
        if (mode === "move") {
          crop = { ...start, x: clamp(start.x + dx, 0, 1 - start.w), y: clamp(start.y + dy, 0, 1 - start.h) };
          return;
        }
        let L = start.x;
        let Tp = start.y;
        let R = start.x + start.w;
        let B = start.y + start.h;
        if (mode.includes("w")) L = clamp(L + dx, 0, R - minW);
        if (mode.includes("e")) R = clamp(R + dx, L + minW, 1);
        if (mode.includes("n")) Tp = clamp(Tp + dy, 0, B - minH);
        if (mode.includes("s")) B = clamp(B + dy, Tp + minH, 1);
        if (n == null) {
          crop = { x: L, y: Tp, w: R - L, h: B - Tp };
          return;
        }
        // A fixed shape grows from the opposite corner or edge and stays inside the picture.
        const hz = mode.includes("e") || mode.includes("w");
        const vt = mode.includes("n") || mode.includes("s");
        let w = R - L;
        let h = B - Tp;
        if (hz && !vt) h = w / n;
        else if (vt && !hz) w = h * n;
        else if (w / h > n) w = h * n;
        else h = w / n;
        const ax = mode.includes("w") ? R : mode.includes("e") ? L : start.x + start.w / 2;
        const ay = mode.includes("n") ? B : mode.includes("s") ? Tp : start.y + start.h / 2;
        const roomW = mode.includes("w") ? ax : mode.includes("e") ? 1 - ax : 2 * Math.min(ax, 1 - ax);
        const roomH = mode.includes("n") ? ay : mode.includes("s") ? 1 - ay : 2 * Math.min(ay, 1 - ay);
        const k = Math.min(1, roomW / w, roomH / h);
        w *= k;
        h *= k;
        crop = {
          w,
          h,
          x: mode.includes("w") ? ax - w : mode.includes("e") ? ax : ax - w / 2,
          y: mode.includes("n") ? ay - h : mode.includes("s") ? ay : ay - h / 2,
        };
      },
      (moved) => {
        if (moved) return;
        past.pop();
        if (mode === "move") togglePlay();
      },
    );
  }

  // ---- saving

  async function save(replace: boolean) {
    if (!item || saving != null) return;
    const from = id; // the prop is empty once the editor is closed (Undo)
    if (!changed) return toast("Nothing changed yet", "info");
    video?.pause();
    saving = 0;
    const keep = clips.map((c) => [Math.round(c.a * 1000), Math.round(c.b * 1000)] as [number, number]);
    const box = cropped && vw && vh ? ([Math.round(crop.x * vw), Math.round(crop.y * vh), cropPx.w, cropPx.h] as [number, number, number, number]) : null;
    try {
      const r = await api.editVideo(from, { keep, mute, crop: box, speed }, replace);
      if (store.viewerId === from && replace) store.viewerId = r.id;
      store.editId = null;
      await store.refreshAll();
      const where = item.on_discord ? " It uploads to Discord in the background." : "";
      toast(replace ? `Saved the edit.${where}` : `Saved as a new meme.${where}`, "success", 8000, {
        label: "Undo",
        run: async () => {
          if (replace) await api.restoreItems([from]);
          await api.trashItems([r.id]);
          if (store.viewerId === r.id) store.viewerId = replace ? from : null;
          await store.refreshAll();
        },
      });
    } catch (e) {
      saving = null;
      toast(String(e), "error");
    }
  }

  async function close() {
    if (saving != null) return;
    if (changed && !(await confirm("Throw away this edit?", `The ${what} stays as it was.`, { confirmLabel: "Throw away", danger: true }))) return;
    store.editId = null;
  }

  function fmt(s: number) {
    const m = Math.floor(s / 60);
    const sec = s - m * 60;
    return `${String(m).padStart(2, "0")}:${sec.toFixed(1).padStart(4, "0")}`;
  }
  function label(s: number) {
    const m = Math.floor(s / 60);
    const sec = s - m * 60;
    return Number.isInteger(Math.round(sec * 100) / 100) ? `${m}:${String(Math.round(sec)).padStart(2, "0")}` : `${m}:${sec.toFixed(1).padStart(4, "0")}`;
  }

  function onKey(e: KeyboardEvent) {
    if ((e.target as HTMLElement)?.closest?.(".dialog")) return;
    const ctrl = e.ctrlKey || e.metaKey;
    const k = e.key.toLowerCase();
    if (saving != null) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (e.key === "Escape") {
      if (selected != null) selected = null;
      else close();
    } else if (e.key === " ") togglePlay();
    else if ((e.key === "Delete" || e.key === "Backspace") && !ctrl) remove();
    else if (e.key === "ArrowLeft") seek(T - (e.shiftKey ? 1 : FRAME));
    else if (e.key === "ArrowRight") seek(T + (e.shiftKey ? 1 : FRAME));
    else if (e.key === "Home") seek(0);
    else if (e.key === "End") seek(total);
    else if (ctrl && k === "z" && !e.shiftKey) undo();
    else if (ctrl && (k === "y" || (k === "z" && e.shiftKey))) redo();
    else if (ctrl && k === "s") save(!e.shiftKey);
    else if (ctrl && (e.key === "=" || e.key === "+")) setZoom(zoom * 1.5);
    else if (ctrl && e.key === "-") setZoom(zoom / 1.5);
    else if (ctrl) return;
    else if (k === "s" || k === "b") split();
    else if (k === "q") trimTo("before");
    else if (k === "w") trimTo("after");
    else if (k === "m") toggleMute();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:window onkeydowncapture={onKey} onresize={measure} />

<div class="editor" role="dialog" aria-label="Edit {what}">
  <div class="bar">
    <Icon name="scissors" />
    <span class="title">Edit {what}</span>
    {#if item}<span class="faint name" title={displayName(item)}>{displayName(item)}</span>{/if}
    <div class="spacer"></div>
    <button class="ghost" onclick={close} disabled={saving != null}>Cancel</button>
    <button onclick={() => save(false)} disabled={!changed || saving != null} title="Keep the original and add the edit as a new meme (Ctrl+Shift+S)">Save as new</button>
    <button class="primary" onclick={() => save(true)} disabled={!changed || saving != null} title="Replace the meme with the edit; the original goes to the trash (Ctrl+S)">
      <Icon name="check" />Save
    </button>
  </div>

  <div class="main">
    <div class="stage" bind:this={stage}>
      {#if item}
        <div class="frame" bind:this={frame} style:width="{fit.w}px" style:height="{fit.h}px">
          <!-- svelte-ignore a11y_media_has_caption -->
          <video
            bind:this={video}
            {src}
            preload="auto"
            muted={mute}
            onloadedmetadata={loaded}
            onplay={() => (playing = true)}
            onpause={() => (playing = false)}
            ontimeupdate={follow}
          ></video>
          {#if cropped}
            <div class="dim"><div style:left="{crop.x * 100}%" style:top="{crop.y * 100}%" style:width="{crop.w * 100}%" style:height="{crop.h * 100}%"></div></div>
          {/if}
          <div class="crop" style:left="{crop.x * 100}%" style:top="{crop.y * 100}%" style:width="{crop.w * 100}%" style:height="{crop.h * 100}%">
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="move" class:can={cropped} onpointerdown={(e) => dragCrop(e, "move")}></div>
            {#each ["n", "s", "e", "w", "ne", "nw", "se", "sw"] as h (h)}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="h {h}" onpointerdown={(e) => dragCrop(e, h)} title="Drag to crop"></div>
            {/each}
            {#if cropped}<span class="size mono">{cropPx.w} × {cropPx.h}</span>{/if}
          </div>
        </div>
      {/if}
      {#if !dur && saving == null}<div class="opening faint">Opening the {what}…</div>{/if}
      {#if saving != null}
        <div class="saving">
          <div>Saving the edit… {Math.round(saving * 100)}%</div>
          <div class="meter"><div style="width: {saving * 100}%"></div></div>
        </div>
      {/if}
    </div>

    <aside class="panel">
      <section>
        <h4>Crop</h4>
        <div class="pills">
          {#each RATIOS as r (r.label)}
            <button class="pill" class:on={ratio === r.r} onclick={() => pickRatio(r.r)}>{r.label}</button>
          {/each}
        </div>
        <div class="note">
          {#if cropped}{cropPx.w} × {cropPx.h}
            <button class="link" onclick={resetCrop}>Reset</button>
          {:else}Drag the corners of the picture{/if}
        </div>
      </section>
      <section>
        <h4>Speed</h4>
        <div class="pills">
          {#each SPEEDS as s (s)}
            <button class="pill" class:on={speed === s} onclick={() => setSpeed(s)}>{s}x</button>
          {/each}
        </div>
      </section>
      {#if !gif}
        <section>
          <h4>Sound</h4>
          <button class="switch" class:off={mute} onclick={toggleMute} title="Sound on / off (M)">
            <span class="knob"></span>{mute ? "Off" : "On"}
          </button>
        </section>
      {/if}
      <section class="out">
        <h4>Result</h4>
        <div class="mono big">{fmt(total / speed)}</div>
        <div class="note">
          {clips.length} {clips.length === 1 ? "clip" : "clips"}{cropped ? ` · ${cropPx.w}×${cropPx.h}` : ""}{speed !== 1 ? ` · ${speed}x` : ""}{mute ? " · no sound" : ""}
        </div>
      </section>
    </aside>
  </div>

  <div class="toolbar">
    <div class="group">
      <button class="ghost icon" onclick={split} title="Split at the playhead (S)" aria-label="Split"><Icon name="scissors" /></button>
      <button class="ghost icon" onclick={remove} title="Delete the selected clip (Del)" aria-label="Delete clip"><Icon name="trash" /></button>
      <button class="ghost icon" onclick={() => trimTo("before")} title="Trim away the start of the clip, up to the playhead (Q)" aria-label="Trim start"><Icon name="trim-start" /></button>
      <button class="ghost icon" onclick={() => trimTo("after")} title="Trim away the end of the clip, from the playhead (W)" aria-label="Trim end"><Icon name="trim-end" /></button>
    </div>
    <div class="group center">
      <button class="icon playbtn" onclick={togglePlay} title="Play / pause (Space)" aria-label="Play or pause"><Icon name={playing ? "pause" : "play"} fill /></button>
      <span class="mono time">{fmt(T)} / {fmt(total)}</span>
    </div>
    <div class="group right">
      <button class="ghost icon" onclick={undo} title="Undo (Ctrl+Z)" aria-label="Undo"><Icon name="undo" /></button>
      <button class="ghost icon" onclick={redo} title="Redo (Ctrl+Y)" aria-label="Redo"><Icon name="redo" /></button>
      <button class="ghost icon" onclick={() => setZoom(zoom / 1.5)} disabled={zoom <= 1} title="Zoom out (Ctrl+scroll)" aria-label="Zoom out"><Icon name="zoom-out" /></button>
      <button class="ghost icon" onclick={() => setZoom(zoom * 1.5)} title="Zoom in (Ctrl+scroll)" aria-label="Zoom in"><Icon name="zoom-in" /></button>
    </div>
  </div>

  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="scroller" bind:this={scroller} onwheel={onWheel}>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="lane"
      style:width="{laneW}px"
      onpointerdown={(e) => scrub(e)}
      onpointermove={(e) => (hover = clamp(xAt(e) / pps, 0, total))}
      onpointerleave={() => (hover = null)}
    >
      <div class="ruler">
        {#each ticks.minor as x (x)}<span class="minor" style:left="{x * pps}px"></span>{/each}
        {#each ticks.major as x (x)}<span class="major" style:left="{x * pps}px"><i>{label(x)}</i></span>{/each}
      </div>
      <div class="track">
        {#each clips as c, i (i)}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div
            class="clip"
            class:sel={selected === i}
            style:left="{clipLeft(i)}px"
            style:width="{(c.b - c.a) * pps}px"
            style:background-image={strip ? `url("${strip}")` : undefined}
            style:background-size="{dur * pps}px 100%"
            style:background-position="{-c.a * pps}px 0"
            onpointerdown={(e) => (e.stopPropagation(), scrub(e, i))}
          >
            <span class="len mono">{(c.b - c.a).toFixed(1)}s</span>
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="end a" onpointerdown={(e) => trimDrag(e, i, "a")} title="Drag to trim"></div>
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="end b" onpointerdown={(e) => trimDrag(e, i, "b")} title="Drag to trim"></div>
          </div>
        {/each}
      </div>
      {#if hover != null && !shift}
        <div class="hover" style:left="{hover * pps}px"></div>
      {/if}
      <div class="playhead" style:left="{T * pps}px"><span class="knob"></span></div>
    </div>
  </div>
  <div class="hints faint">
    Drag a clip's ends to trim · <kbd>S</kbd> split · <kbd>Del</kbd> delete clip · <kbd>Q</kbd>/<kbd>W</kbd> trim to the playhead ·
    <kbd>Space</kbd> play · <kbd>←</kbd><kbd>→</kbd> frame · <kbd>Ctrl</kbd>+scroll zoom · drag the picture's corners to crop
  </div>
</div>

<style>
  .editor {
    --blue: #3d8bff;
    position: fixed;
    inset: 0;
    z-index: 88;
    background: #121212;
    display: grid;
    grid-template-rows: auto 1fr auto auto auto;
    user-select: none;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 14px;
    border-bottom: 1px solid #222;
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
    grid-template-columns: 1fr 250px;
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
  video {
    display: block;
    width: 100%;
    height: 100%;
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
    cursor: pointer;
  }
  .move.can {
    cursor: move;
  }
  .h {
    position: absolute;
    width: 20px;
    height: 20px;
    margin: -10px 0 0 -10px;
    z-index: 1;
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
  .h.ne,
  .h.sw {
    cursor: nesw-resize;
  }
  .h.nw,
  .h.se {
    cursor: nwse-resize;
  }
  .size {
    position: absolute;
    left: 8px;
    top: 8px;
    font-size: 11px;
    background: rgba(0, 0, 0, 0.65);
    padding: 1px 6px;
    border-radius: 4px;
    pointer-events: none;
  }
  .opening {
    position: absolute;
  }
  .saving {
    position: absolute;
    inset: 0;
    display: grid;
    place-content: center;
    gap: 10px;
    background: rgba(0, 0, 0, 0.6);
    text-align: center;
    z-index: 5;
  }
  .meter {
    width: 320px;
    height: 6px;
    border-radius: 3px;
    background: #333;
    overflow: hidden;
  }
  .meter div {
    height: 100%;
    background: var(--blue);
    transition: width 0.2s;
  }
  .panel {
    border-left: 1px solid #222;
    padding: 12px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  section {
    background: #1b1b1b;
    border-radius: 8px;
    padding: 10px 12px 12px;
  }
  h4 {
    margin: 0 0 8px;
    font-size: 12px;
    font-weight: 500;
    color: #aaa;
  }
  .pills {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 6px;
  }
  .pill {
    justify-content: center;
    padding: 6px 0;
    font-size: 12px;
    background: #121212;
    border: 1px solid #333;
    border-radius: 6px;
  }
  .pill.on {
    background: #f2f2f2;
    color: #111;
    border-color: #f2f2f2;
  }
  .note {
    margin-top: 8px;
    font-size: 12px;
    color: #888;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--blue);
    font-size: 12px;
    cursor: pointer;
  }
  .switch {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    background: none;
    border: none;
    padding: 0;
    font-size: 13px;
  }
  .switch .knob {
    width: 34px;
    height: 20px;
    border-radius: 10px;
    background: #f2f2f2;
    position: relative;
  }
  .switch .knob::after {
    content: "";
    position: absolute;
    top: 3px;
    left: 17px;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: #121212;
    transition: left 0.12s;
  }
  .switch.off .knob {
    background: #444;
  }
  .switch.off .knob::after {
    left: 3px;
    background: #999;
  }
  .out .big {
    font-size: 20px;
  }
  .toolbar {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    padding: 6px 14px;
    margin: 0 10px;
    background: #1b1b1b;
    border-radius: 8px;
  }
  .group {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .group.center {
    gap: 12px;
  }
  .group.right {
    justify-content: flex-end;
  }
  .group :global(button.icon) {
    width: 34px;
    height: 32px;
    justify-content: center;
  }
  .playbtn {
    background: none;
    border: none;
  }
  .time {
    font-size: 13px;
    font-weight: 600;
  }
  .scroller {
    overflow-x: auto;
    overflow-y: hidden;
    padding: 4px 22px 0;
  }
  .lane {
    position: relative;
    min-width: 100%;
    height: 110px;
    cursor: pointer;
    touch-action: none;
  }
  .ruler {
    position: relative;
    height: 26px;
    border-bottom: 1px solid #2a2a2a;
  }
  .major,
  .minor {
    position: absolute;
    bottom: 0;
    width: 1px;
    background: #555;
  }
  .minor {
    height: 4px;
  }
  .major {
    height: 8px;
    background: #888;
  }
  .major i {
    position: absolute;
    bottom: 9px;
    left: 3px;
    font-style: normal;
    font-size: 10px;
    color: #aaa;
    white-space: nowrap;
  }
  .track {
    position: relative;
    height: 52px;
    margin-top: 14px;
  }
  .clip {
    position: absolute;
    top: 0;
    bottom: 0;
    border: 2px solid #e8e8e8;
    border-radius: 6px;
    background-color: #333;
    background-repeat: no-repeat;
    box-sizing: border-box;
    cursor: pointer;
    overflow: hidden;
  }
  .clip.sel {
    border-color: var(--blue);
    box-shadow: 0 0 0 1px var(--blue);
  }
  .len {
    position: absolute;
    left: 14px;
    top: 3px;
    font-size: 10px;
    background: rgba(0, 0, 0, 0.6);
    padding: 0 4px;
    border-radius: 3px;
    pointer-events: none;
  }
  .end {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 12px;
    background: #e8e8e8;
    cursor: ew-resize;
    display: grid;
    place-items: center;
  }
  .clip.sel .end {
    background: var(--blue);
  }
  .end::after {
    content: "";
    width: 2px;
    height: 16px;
    border-radius: 1px;
    background: #333;
  }
  .end.a {
    left: 0;
  }
  .end.b {
    right: 0;
  }
  .hover {
    position: absolute;
    top: 26px;
    bottom: 0;
    width: 1px;
    background: rgba(255, 255, 255, 0.3);
    pointer-events: none;
  }
  .playhead {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: #fff;
    pointer-events: none;
    z-index: 3;
  }
  .playhead .knob {
    position: absolute;
    top: 12px;
    left: -6px;
    width: 14px;
    height: 14px;
    background: #fff;
    border-radius: 3px 3px 50% 50%;
  }
  .hints {
    font-size: 12px;
    padding: 4px 22px 10px;
  }
</style>
