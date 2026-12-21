<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./Icon.svelte";
  import { store, toast, confirm } from "./store.svelte";
  import { api, fileSrc, displayName, type ItemDetail } from "./api";
  import { speedAt, playLength, SLOWEST, FASTEST, type SpeedPoint } from "./speedCurve";

  // A small clip editor in the style of Medal / CapCut. The video is a clip on the timeline:
  // drag its ends to trim, split it at the playhead (S) and delete clips (Del); the rest closes
  // up. Crop with the handles on the picture; speed and sound in the side panel. The speed is
  // one number, or a curve under the clips: points of (time in the original, speed) that are
  // dragged up and down, so the speed stays with the footage when clips are cut. Nothing is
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
  /** The speed curve's lane: its height, and the room above 4x and below 0.25x. */
  const CURVE_H = 104;
  const CURVE_PAD = 10;
  const GRID = [4, 2, 1, 0.5, 0.25];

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
  /** The speed curve's points in order of time, or null for one speed. */
  let curve = $state<SpeedPoint[] | null>(null);
  /** The point being dragged (its place in `curve`). */
  let held = $state<number | null>(null);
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
  let sped = $derived(curve ? curve.some((p) => p.v !== 1) : speed !== 1);
  let changed = $derived(mute || cropped || sped || clips.length !== 1 || (clips[0] && (clips[0].a > 0.01 || clips[0].b < dur - 0.01)));
  /** How long the result plays. */
  let outLen = $derived(curve ? playLength(clips, curve) : total / speed);
  /** The curve's line over each clip, and the points that lie in a clip. */
  let lines = $derived.by(() => {
    if (!curve) return [];
    const pts = curve;
    return clips.map((c, i) => {
      const w = (c.b - c.a) * pps;
      const n = Math.max(2, Math.min(4000, Math.ceil(w / 3)));
      let d = "";
      for (let k = 0; k <= n; k++) {
        const t = c.a + ((c.b - c.a) * k) / n;
        d += `${k ? "L" : "M"}${((w * k) / n).toFixed(1)} ${yOf(speedAt(pts, t)).toFixed(1)}`;
      }
      return { i, d };
    });
  });
  let handles = $derived.by(() => {
    if (!curve) return [];
    const out: { j: number; i: number; x: number; y: number; v: number }[] = [];
    curve.forEach((p, j) => {
      const i = clips.findIndex((c) => p.t >= c.a - 1e-6 && p.t <= c.b + 1e-6);
      if (i >= 0) out.push({ j, i, x: (starts[i] + p.t - clips[i].a) * pps, y: yOf(p.v), v: p.v });
    });
    return out;
  });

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
    // Also when the curve or the playhead moves while paused.
    void [speed, curve, T];
    pace();
  });
  /** Play at the speed the result has at this spot. */
  function pace() {
    if (!video) return;
    const r = curve ? speedAt(curve, video.currentTime) : speed;
    if (Math.abs(video.playbackRate - r) > 0.01) video.playbackRate = r;
  }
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
    pace();
    measure();
  }

  const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

  // ---- history

  const snap = () => JSON.stringify({ clips, mute, speed, curve, crop, ratio });
  function snapshot() {
    past.push(snap());
    if (past.length > 100) past.shift();
    future = [];
  }
  function restoreFrom(from: string[], to: string[]) {
    const s = from.pop();
    if (!s) return;
    to.push(snap());
    ({ clips, mute, speed, curve, crop, ratio } = JSON.parse(s));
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
    pace();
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
    if (s === speed && !curve) return;
    snapshot();
    speed = s;
    curve = null;
  }

  // ---- speed curve

  const yOf = (v: number) => CURVE_PAD + (1 - Math.log(v / SLOWEST) / Math.log(FASTEST / SLOWEST)) * (CURVE_H - 2 * CURVE_PAD);
  const vOf = (y: number) => SLOWEST * (FASTEST / SLOWEST) ** clamp(1 - (y - CURVE_PAD) / (CURVE_H - 2 * CURVE_PAD), 0, 1);
  const times = (v: number) => `${v >= 1.95 || Number.isInteger(v) ? Math.round(v * 10) / 10 : Math.round(v * 100) / 100}x`;
  /** Switch the curve on (a flat line over what is kept, at the speed so far) or off. */
  function toggleCurve() {
    snapshot();
    if (curve) {
      curve = null;
      return;
    }
    const a = Math.min(...clips.map((c) => c.a));
    const b = Math.max(...clips.map((c) => c.b));
    curve = [
      { t: a, v: speed },
      { t: b, v: speed },
    ];
  }
  function flatten() {
    if (!curve) return;
    snapshot();
    curve = curve.filter((_, j) => j === 0 || j === curve!.length - 1).map((p) => ({ ...p, v: 1 }));
  }
  function curveY(e: PointerEvent | MouseEvent) {
    return e.clientY - scroller!.querySelector(".speedlane")!.getBoundingClientRect().top;
  }
  /** Press on the line: a new point there, which can be dragged at once. */
  function addPoint(e: PointerEvent) {
    if (e.button !== 0 || !curve) return;
    e.stopPropagation();
    e.preventDefault();
    const x = xAt(e) / pps;
    const i = clips.findIndex((c, k) => x >= starts[k] && x <= starts[k] + c.b - c.a);
    if (i < 0) return;
    const t = clips[i].a + x - starts[i];
    snapshot();
    const j = curve.findIndex((p) => p.t > t);
    const at = j < 0 ? curve.length : j;
    curve = [...curve.slice(0, at), { t, v: speedAt(curve, t) }, ...curve.slice(at)];
    movePoint(e, at, i, true);
  }
  /** Drag point `j` (shown in clip `i`): up and down is the speed, sideways the time. */
  function movePoint(e: PointerEvent, j: number, i: number, added = false) {
    if (e.button !== 0 || !curve) return;
    e.stopPropagation();
    e.preventDefault();
    if (!added) snapshot();
    held = j;
    const p0 = { ...curve[j] };
    const x0 = e.clientX;
    const y0 = curveY(e) - yOf(p0.v);
    const c = clips[i];
    drag(
      (ev) => {
        if (!curve) return;
        let v = vOf(curveY(ev) - y0);
        // Normal speed is easy to hit.
        if (Math.abs(yOf(v) - yOf(1)) < 4) v = 1;
        const lo = Math.max(c.a, j > 0 ? curve[j - 1].t + 0.02 : 0);
        const hi = Math.min(c.b, j < curve.length - 1 ? curve[j + 1].t - 0.02 : dur);
        const t = lo <= hi ? clamp(p0.t + (ev.clientX - x0) / pps, lo, hi) : p0.t;
        curve[j] = { t, v };
      },
      (moved) => {
        held = null;
        if (!moved && !added) past.pop();
      },
    );
  }
  function removePoint(e: MouseEvent, j: number) {
    e.preventDefault();
    e.stopPropagation();
    if (!curve) return;
    if (curve.length <= 2) return toast("The line needs two points. Reset makes it flat again.", "info");
    snapshot();
    curve = curve.filter((_, k) => k !== j);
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
      const line = curve ? curve.map((p) => [Math.round(p.t * 1000), Math.round(p.v * 1000) / 1000] as [number, number]) : null;
      const r = await api.editVideo(from, { keep, mute, crop: box, speed, curve: line }, replace);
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
    else if (ctrl && k === "s") save(e.shiftKey); // plain Ctrl+S never replaces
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
    <button onclick={() => save(true)} disabled={!changed || saving != null} title="Replace the meme with the edit; the original goes to the trash (Ctrl+Shift+S)">Replace original</button>
    <button class="primary" onclick={() => save(false)} disabled={!changed || saving != null} title="Keep the original and add the edit as a new meme (Ctrl+S)">
      <Icon name="check" />Save as new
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
            <button class="pill" class:on={!curve && speed === s} onclick={() => setSpeed(s)}>{s}x</button>
          {/each}
          <button class="pill wide" class:on={!!curve} onclick={toggleCurve} title="A speed that changes along the {what}">
            <Icon name="curve" />Curve
          </button>
        </div>
        {#if curve}
          <div class="note wrap">
            <span>Click the line under the clips to add a point, then drag it up or down. Double-click a point to remove it.</span>
            {#if sped || curve.length > 2}<button class="link" onclick={flatten}>Reset</button>{/if}
          </div>
        {/if}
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
        <div class="mono big">{fmt(outLen)}</div>
        <div class="note">
          {clips.length} {clips.length === 1 ? "clip" : "clips"}{cropped ? ` · ${cropPx.w}×${cropPx.h}` : ""}{curve ? (sped ? " · speed curve" : "") : speed !== 1 ? ` · ${speed}x` : ""}{mute ? " · no sound" : ""}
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
      {#if curve}<span class="mono now" title="The speed at the playhead">{times(speedAt(curve, srcNow()))}</span>{/if}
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
      style:height="{curve ? 118 + CURVE_H : 110}px"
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
      {#if curve}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div class="speedlane" style:height="{CURVE_H}px" onpointerdown={addPoint}>
          <div class="scale">
            {#each [4, 1, 0.25] as v (v)}<i style:top="{yOf(v)}px">{v === 0.25 ? "¼" : v}x</i>{/each}
          </div>
          <svg width={laneW} height={CURVE_H}>
            {#each GRID as v (v)}<line class:one={v === 1} x1="0" x2={laneW} y1={yOf(v)} y2={yOf(v)} />{/each}
            {#each lines as l (l.i)}
              <g transform="translate({clipLeft(l.i)} 0)">
                <path class="fill" d="{l.d}V{CURVE_H}H0Z" />
                <path class="line" d={l.d} />
              </g>
            {/each}
          </svg>
          {#each handles as h (h.j + ":" + h.i)}
            <button
              class="point"
              class:held={held === h.j}
              style:left="{h.x}px"
              style:top="{h.y}px"
              aria-label="Speed point, {times(h.v)}"
              onpointerdown={(e) => movePoint(e, h.j, h.i)}
              ondblclick={(e) => removePoint(e, h.j)}
              oncontextmenu={(e) => removePoint(e, h.j)}
            >
              <span class="mono" class:below={h.y < 26}>{times(h.v)}</span>
            </button>
          {/each}
        </div>
      {/if}
      {#if hover != null && !shift && held == null}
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
  .pill.wide {
    grid-column: 1 / -1;
    gap: 6px;
  }
  .note.wrap {
    align-items: flex-start;
    line-height: 1.4;
  }
  .now {
    font-size: 12px;
    color: var(--blue);
    min-width: 40px;
  }
  .speedlane {
    position: relative;
    margin-top: 8px;
    cursor: crosshair;
  }
  .speedlane svg {
    display: block;
    overflow: visible;
  }
  .speedlane line {
    stroke: #262626;
    stroke-width: 1;
  }
  .speedlane line.one {
    stroke: #4a4a4a;
    stroke-dasharray: 4 4;
  }
  .speedlane .fill {
    fill: rgba(61, 139, 255, 0.12);
  }
  .speedlane .line {
    fill: none;
    stroke: var(--blue);
    stroke-width: 2;
    stroke-linejoin: round;
  }
  .scale {
    position: sticky;
    left: 0;
    width: 0;
    height: 0;
    z-index: 1;
    pointer-events: none;
  }
  .scale i {
    position: absolute;
    right: 3px;
    margin-top: -6px;
    font-style: normal;
    font-size: 9px;
    line-height: 12px;
    color: #777;
    white-space: nowrap;
  }
  .point {
    position: absolute;
    width: 22px;
    height: 22px;
    margin: -11px 0 0 -11px;
    padding: 0;
    background: none;
    border: none;
    cursor: grab;
    z-index: 2;
  }
  .point::after {
    content: "";
    position: absolute;
    inset: 5px;
    border-radius: 50%;
    background: #fff;
    border: 2px solid var(--blue);
  }
  .point.held {
    cursor: grabbing;
  }
  .point.held::after,
  .point:hover::after {
    inset: 3px;
  }
  .point span {
    display: none;
    position: absolute;
    left: 50%;
    bottom: 22px;
    transform: translateX(-50%);
    font-size: 10px;
    background: rgba(0, 0, 0, 0.8);
    padding: 1px 5px;
    border-radius: 4px;
    pointer-events: none;
    white-space: nowrap;
  }
  .point span.below {
    bottom: auto;
    top: 22px;
  }
  .point.held span,
  .point:hover span {
    display: block;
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
