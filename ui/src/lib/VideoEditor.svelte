<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "./Icon.svelte";
  import { store, toast, confirm } from "./store.svelte";
  import { api, fileSrc, displayName, type ItemDetail } from "./api";

  // Trim and cut a video. The timeline is split into parts; each part is kept or cut out.
  // Nothing is written until Save: ffmpeg then renders only the kept parts (see edit.rs).
  let { id }: { id: number } = $props();

  type Part = { a: number; b: number; off: boolean };
  const FRAME = 1 / 30;
  /** Parts thinner than this (seconds) are dropped after a drag. */
  const MIN = 0.05;

  let item = $state<ItemDetail | null>(null);
  let video = $state<HTMLVideoElement>();
  let track = $state<HTMLDivElement>();
  let strip = $state<string | null>(null);
  let dur = $state(0);
  let t = $state(0);
  let playing = $state(false);
  let parts = $state<Part[]>([]);
  let mute = $state(false);
  let selected = $state<number | null>(null);
  let saving = $state<number | null>(null);
  let past: string[] = [];
  let future: string[] = [];

  let kept = $derived(parts.filter((p) => !p.off));
  let length = $derived(kept.reduce((s, p) => s + p.b - p.a, 0));
  let changed = $derived(mute || parts.length > 1 || parts.some((p) => p.off));

  onMount(() => {
    api.getItem(id).then((d) => (item = d), (e) => (toast(String(e), "error"), close()));
    api.videoStrip(id).then((p) => (strip = p ? fileSrc(p) ?? null : null), () => {});
    const un = listen<{ id: number; progress: number }>("edit-progress", (e) => {
      if (e.payload.id === id && saving != null) saving = e.payload.progress;
    });
    return () => {
      un.then((f) => f());
    };
  });

  function loaded() {
    if (!video) return;
    dur = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : (item?.duration_ms ?? 0) / 1000;
    if (!parts.length) parts = [{ a: 0, b: dur, off: false }];
  }

  // ---- history

  function snapshot() {
    past.push(JSON.stringify({ parts, mute }));
    if (past.length > 100) past.shift();
    future = [];
  }
  function restoreFrom(from: string[], to: string[]) {
    const s = from.pop();
    if (!s) return;
    to.push(JSON.stringify({ parts, mute }));
    const v = JSON.parse(s);
    parts = v.parts;
    mute = v.mute;
    selected = null;
  }
  const undo = () => restoreFrom(past, future);
  const redo = () => restoreFrom(future, past);

  // ---- editing

  function partAt(x: number) {
    const i = parts.findIndex((p) => x >= p.a && x < p.b);
    return i < 0 ? parts.length - 1 : i;
  }
  /** Split the part under `x` in two; returns false if `x` is too close to an edge. */
  function splitAt(x: number, record = true) {
    const i = partAt(x);
    const p = parts[i];
    if (!p || x - p.a < MIN || p.b - x < MIN) return false;
    if (record) snapshot();
    parts = [...parts.slice(0, i), { ...p, b: x }, { ...p, a: x }, ...parts.slice(i + 1)];
    return true;
  }
  /** Join neighbouring parts that are both cut out, and drop slivers. */
  function tidy(list: Part[]) {
    const out: Part[] = [];
    for (const p of list) {
      if (p.b - p.a < MIN && list.length > 1) {
        if (out.length) out[out.length - 1].b = p.b;
        continue;
      }
      const last = out[out.length - 1];
      if (last && last.off && p.off) last.b = p.b;
      else out.push({ ...p });
    }
    if (out.length) {
      out[0].a = 0;
      out[out.length - 1].b = dur;
    }
    return out;
  }
  function setParts(list: Part[]) {
    const next = tidy(list);
    if (!next.some((p) => !p.off)) {
      toast("Keep at least one part", "info");
      return false;
    }
    parts = next;
    return true;
  }
  function toggleCut(i = selected ?? partAt(t + 0.001)) {
    const p = parts[i];
    if (!p) return;
    snapshot();
    if (!setParts(parts.map((q, j) => (j === i ? { ...q, off: !q.off } : q)))) past.pop();
    selected = null;
  }
  function split() {
    if (!splitAt(t)) toast("Move the playhead away from the edge of a part to split there", "info");
  }
  function trimStart() {
    snapshot();
    splitAt(t, false);
    if (!setParts(parts.map((p) => (p.b <= t + 1e-6 ? { ...p, off: true } : p)))) past.pop();
  }
  function trimEnd() {
    snapshot();
    splitAt(t, false);
    if (!setParts(parts.map((p) => (p.a >= t - 1e-6 ? { ...p, off: true } : p)))) past.pop();
  }
  function toggleMute() {
    snapshot();
    mute = !mute;
  }

  // ---- playback

  function seek(x: number) {
    t = Math.min(Math.max(0, x), dur);
    if (video) video.currentTime = t;
  }
  function togglePlay() {
    if (!video) return;
    if (video.paused) {
      const first = kept[0];
      const last = kept[kept.length - 1];
      if (first && (t >= last.b - FRAME || t < first.a)) seek(first.a);
      video.play();
    } else video.pause();
  }
  /** While playing, jump over the parts that are cut out, and loop over what's kept. */
  function skipCut() {
    if (!video || video.paused) return;
    t = video.currentTime;
    const p = parts[partAt(t)];
    if (p?.off || t >= dur - 0.01) {
      const next = kept.find((k) => k.a >= (p?.b ?? dur) - 1e-6) ?? kept[0];
      if (next) {
        video.currentTime = next.a;
        t = next.a;
      }
    }
  }
  $effect(() => {
    if (!playing || !video) return;
    let raf = 0;
    const tick = () => {
      skipCut();
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });

  // ---- timeline pointer handling

  const pct = (x: number) => (dur ? (x / dur) * 100 : 0);
  function timeAt(e: PointerEvent) {
    const r = track!.getBoundingClientRect();
    return Math.min(Math.max(0, ((e.clientX - r.left) / r.width) * dur), dur);
  }
  function onTrackDown(e: PointerEvent) {
    if (e.button !== 0 || !dur) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    const x = timeAt(e);
    selected = partAt(x);
    seek(x);
    const move = (ev: PointerEvent) => seek(timeAt(ev));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }
  /** Drag the edge between part `i` and part `i + 1`. */
  function dragEdge(e: PointerEvent, i: number) {
    if (e.button !== 0) return;
    e.stopPropagation();
    e.preventDefault();
    snapshot();
    const before = parts;
    let list = parts.map((p) => ({ ...p }));
    // The outer grips: start a cut-out part of zero width at that end, then drag its edge.
    if (i === -1) {
      list = [{ a: 0, b: 0, off: true }, ...list];
      i = 0;
    } else if (i === list.length - 1) {
      list = [...list, { a: dur, b: dur, off: true }];
    }
    parts = list;
    selected = null;
    const lo = parts[i].a;
    const hi = parts[i + 1].b;
    const move = (ev: PointerEvent) => {
      const x = Math.min(Math.max(timeAt(ev), lo), hi);
      parts[i].b = x;
      parts[i + 1].a = x;
      seek(x);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      if (!setParts(parts)) {
        parts = before;
        past.pop();
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }

  // ---- saving

  async function save(replace: boolean) {
    if (!item || saving != null) return;
    if (!changed) return toast("Nothing changed yet", "info");
    video?.pause();
    saving = 0;
    const keep = kept.map((p) => [Math.round(p.a * 1000), Math.round(p.b * 1000)] as [number, number]);
    try {
      const r = await api.editVideo(id, keep, mute, replace);
      const old = id;
      if (store.viewerId === old) store.viewerId = replace ? r.id : store.viewerId;
      store.editId = null;
      await store.refreshAll();
      const where = item.on_discord ? " It uploads to Discord in the background." : "";
      toast(replace ? `Saved the edit.${where}` : `Saved as a new meme.${where}`, "success", 8000, {
        label: "Undo",
        run: async () => {
          if (replace) await api.restoreItems([old]);
          await api.trashItems([r.id]);
          if (store.viewerId === r.id) store.viewerId = replace ? old : null;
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
    if (changed && !(await confirm("Throw away this edit?", "The video stays as it was.", { confirmLabel: "Throw away", danger: true }))) return;
    store.editId = null;
  }

  function fmt(s: number) {
    const m = Math.floor(s / 60);
    const sec = s - m * 60;
    return `${m}:${sec.toFixed(1).padStart(4, "0")}`;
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
    if (e.key === "Escape") close();
    else if (e.key === " ") togglePlay();
    else if (e.key === "ArrowLeft") seek(t - (e.shiftKey ? 1 : FRAME));
    else if (e.key === "ArrowRight") seek(t + (e.shiftKey ? 1 : FRAME));
    else if (e.key === "Home") seek(kept[0]?.a ?? 0);
    else if (e.key === "End") seek(kept[kept.length - 1]?.b ?? dur);
    else if (ctrl && k === "z" && !e.shiftKey) undo();
    else if (ctrl && (k === "y" || (k === "z" && e.shiftKey))) redo();
    else if (ctrl && k === "s") save(!e.shiftKey);
    else if (ctrl) return;
    else if (k === "s") split();
    else if (e.key === "Delete" || e.key === "Backspace" || k === "x") toggleCut();
    else if (k === "i") trimStart();
    else if (k === "o") trimEnd();
    else if (k === "m") toggleMute();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="editor" role="dialog" aria-label="Edit video">
  <div class="bar">
    <Icon name="scissors" />
    <span class="title">Edit video</span>
    {#if item}<span class="faint name" title={displayName(item)}>{displayName(item)}</span>{/if}
    <div class="spacer"></div>
    <button class="ghost" onclick={close} disabled={saving != null}>Cancel</button>
    <button onclick={() => save(false)} disabled={!changed || saving != null} title="Keep the original and add the edit as a new meme (Ctrl+Shift+S)">Save as new</button>
    <button class="primary" onclick={() => save(true)} disabled={!changed || saving != null} title="Replace the meme with the edit; the original goes to the trash (Ctrl+S)">
      <Icon name="check" />Save
    </button>
  </div>

  <div class="stage">
    {#if item}
      <!-- svelte-ignore a11y_media_has_caption -->
      <video
        bind:this={video}
        src={fileSrc(item.media_path)}
        preload="auto"
        muted={mute}
        onloadedmetadata={loaded}
        onplay={() => (playing = true)}
        onpause={() => ((playing = false), video && (t = video.currentTime))}
        onseeked={() => !playing && video && (t = video.currentTime)}
        ontimeupdate={skipCut}
        onclick={togglePlay}
      ></video>
    {/if}
    {#if saving != null}
      <div class="saving">
        <div class="label">Saving the edit… {Math.round(saving * 100)}%</div>
        <div class="meter"><div style="width: {saving * 100}%"></div></div>
      </div>
    {/if}
  </div>

  <div class="tools">
    <button class="icon play" onclick={togglePlay} title="Play / pause (Space)" aria-label="Play or pause"><Icon name={playing ? "pause" : "play"} /></button>
    <span class="mono time">{fmt(t)} <span class="faint">/ {fmt(dur)}</span></span>
    <div class="spacer"></div>
    <button class="ghost" onclick={trimStart} title="Cut everything before the playhead (I)"><Icon name="trim-start" />Start here</button>
    <button class="ghost" onclick={trimEnd} title="Cut everything after the playhead (O)"><Icon name="trim-end" />End here</button>
    <button class="ghost" onclick={split} title="Split at the playhead, then cut a part out (S)"><Icon name="split" />Split</button>
    <button class="ghost" onclick={() => toggleCut()} title="Cut out the selected part, or bring it back (Del)">
      <Icon name="scissors" />{parts[selected ?? partAt(t + 0.001)]?.off ? "Keep part" : "Cut part"}
    </button>
    <button class="ghost" class:on={mute} onclick={toggleMute} title="Remove the sound (M)"><Icon name={mute ? "volume-x" : "volume"} />{mute ? "No sound" : "Sound"}</button>
    <button class="ghost icon" onclick={undo} title="Undo (Ctrl+Z)" aria-label="Undo"><Icon name="undo" /></button>
    <div class="spacer"></div>
    <span class="result" class:changed>{changed ? `New length ${fmt(length)}` : "No changes"}</span>
  </div>

  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="track" bind:this={track} onpointerdown={onTrackDown} style:background-image={strip ? `url("${strip}")` : undefined}>
    {#each parts as p, i (i + ":" + p.a)}
      <div class="part" class:off={p.off} class:sel={selected === i} style:left="{pct(p.a)}%" style:width="{pct(p.b - p.a)}%">
        {#if p.off}<Icon name="scissors" size={14} />{/if}
      </div>
    {/each}
    {#if parts.length && !parts[0].off}
      <div class="grip start" style:left="0%" onpointerdown={(e) => dragEdge(e, -1)} title="Drag to trim the start"></div>
    {/if}
    {#each parts.slice(0, -1) as p, i (i + ":" + p.b)}
      <div
        class="edge"
        class:grip={p.off !== parts[i + 1].off}
        class:start={p.off && !parts[i + 1].off}
        class:end={!p.off && parts[i + 1].off}
        style:left="{pct(p.b)}%"
        onpointerdown={(e) => dragEdge(e, i)}
        title="Drag to move this cut"
      ></div>
    {/each}
    {#if parts.length && !parts[parts.length - 1].off}
      <div class="grip end" style:left="100%" onpointerdown={(e) => dragEdge(e, parts.length - 1)} title="Drag to trim the end"></div>
    {/if}
    <div class="playhead" style:left="{pct(t)}%"></div>
  </div>
  <div class="hints faint">
    <kbd>Space</kbd> play · <kbd>←</kbd><kbd>→</kbd> frame (<kbd>Shift</kbd> 1 s) · <kbd>I</kbd>/<kbd>O</kbd> start/end here · <kbd>S</kbd> split ·
    <kbd>Del</kbd> cut part · <kbd>M</kbd> sound · drag the yellow grips to trim
  </div>
</div>

<style>
  .editor {
    position: fixed;
    inset: 0;
    z-index: 88;
    background: rgba(11, 12, 13, 0.98);
    display: grid;
    grid-template-rows: auto 1fr auto auto auto;
  }
  .bar,
  .tools {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
  }
  .bar {
    border-bottom: 1px solid var(--line);
  }
  .title {
    font-weight: 600;
  }
  .name {
    max-width: 40vw;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .stage {
    position: relative;
    display: grid;
    place-items: center;
    min-height: 0;
    padding: 14px;
  }
  video {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    min-height: 0;
    cursor: pointer;
  }
  .saving {
    position: absolute;
    inset: 0;
    display: grid;
    place-content: center;
    gap: 10px;
    background: rgba(0, 0, 0, 0.6);
    text-align: center;
  }
  .meter {
    width: 320px;
    height: 6px;
    border-radius: 3px;
    background: var(--bg-3, #333);
    overflow: hidden;
  }
  .meter div {
    height: 100%;
    background: var(--accent);
    transition: width 0.2s;
  }
  .tools {
    border-top: 1px solid var(--line);
    flex-wrap: wrap;
  }
  .time {
    font-size: 13px;
    min-width: 120px;
  }
  .on {
    color: var(--accent-text);
  }
  .result {
    font-size: 12px;
    color: var(--text-3, #888);
  }
  .result.changed {
    color: var(--accent-text);
  }
  .track {
    position: relative;
    height: 58px;
    margin: 4px 22px 8px;
    border-radius: 6px;
    background-color: var(--bg-2, #1c1d1f);
    background-size: 100% 100%;
    cursor: text;
    touch-action: none;
    user-select: none;
  }
  .part {
    position: absolute;
    top: 0;
    bottom: 0;
    display: grid;
    place-items: center;
    color: #fff;
    box-sizing: border-box;
  }
  .part.off {
    background: repeating-linear-gradient(135deg, rgba(0, 0, 0, 0.78) 0 6px, rgba(0, 0, 0, 0.62) 6px 12px);
  }
  .part.sel {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .edge,
  .grip {
    position: absolute;
    top: -4px;
    bottom: -4px;
    width: 12px;
    margin-left: -6px;
    cursor: ew-resize;
    z-index: 2;
  }
  .edge::after {
    content: "";
    position: absolute;
    left: 5px;
    top: 4px;
    bottom: 4px;
    width: 2px;
    background: rgba(255, 255, 255, 0.85);
  }
  .grip::after {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    width: 7px;
    background: #f5c542;
    border-radius: 3px;
  }
  .grip.start::after {
    left: 5px;
  }
  .grip.end::after {
    left: 0;
  }
  .playhead {
    position: absolute;
    top: -6px;
    bottom: -6px;
    width: 2px;
    margin-left: -1px;
    background: #fff;
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.5);
    pointer-events: none;
    z-index: 3;
  }
  .hints {
    font-size: 12px;
    padding: 0 22px 12px;
  }
</style>
