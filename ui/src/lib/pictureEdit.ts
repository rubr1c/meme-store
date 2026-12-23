// The picture editor's edit and how it is drawn. The preview and the saved picture come from
// the same code (`render`), so they are the same picture.

import { drawOn, layBar, type Bar, type MemeText, type Sticker } from "./memeText";

export type Box = { x: number; y: number; w: number; h: number };
/** One picture of the result: the meme itself, then the ones stitched to it. */
export type Part = {
  key: number;
  /** The meme it came from (null: not from the library). */
  id: number | null;
  name: string;
  img: CanvasImageSource;
  /** The picture's own size. */
  w: number;
  h: number;
  /** Quarter turns to the right, after the flip. */
  turn: number;
  flip: boolean;
  /** The part that is kept, 0..1 of the turned picture. */
  crop: Box;
};
/** An area made unreadable, 0..1 of its part's turned picture (so it stays put when cropping). */
export type Blur = Box & {
  key: number;
  part: number;
  pixel: boolean;
  /** How strong, 0 (still nearly readable) to 1; 0.5 is the usual. */
  amount: number;
  /** An oval instead of a box (faces). */
  round: boolean;
};
export type PictureEdit = {
  parts: Part[];
  /** Stitched side by side (else one under the other). */
  across: boolean;
  blurs: Blur[];
  /** Deep-fry, 0 (off) to 1. */
  fry: number;
  /** Words on the result (memeText.ts): places are parts of the stitched picture. */
  texts: MemeText[];
  /** A caption bar above the picture. */
  bar: Bar;
  /** Other pictures laid on top, under the words. */
  stickers: Sticker[];
};

export const FULL: Box = { x: 0, y: 0, w: 1, h: 1 };
/** The biggest side a saved picture may have. */
const BIGGEST = 8000;

export const turned = (p: Part) => (p.turn % 2 ? { w: p.h, h: p.w } : { w: p.w, h: p.h });
/** The kept part in pixels of the turned picture. */
export function kept(p: Part) {
  const t = turned(p);
  return { x: p.crop.x * t.w, y: p.crop.y * t.h, w: Math.max(1, p.crop.w * t.w), h: Math.max(1, p.crop.h * t.h) };
}

/** A box of the turned picture after one more quarter turn to the right. */
export const turnBox = (b: Box): Box => ({ x: 1 - b.y - b.h, y: b.x, w: b.h, h: b.w });
/** … after a turn to the left. */
export const turnBoxBack = (b: Box): Box => ({ x: b.y, y: 1 - b.x - b.w, w: b.h, h: b.w });
export const flipBox = (b: Box): Box => ({ ...b, x: 1 - b.x - b.w });

/** Where every part goes in the result, and the result's size. */
export function layout(e: PictureEdit) {
  const first = kept(e.parts[0]);
  let at = 0;
  const rects = e.parts.map((p) => {
    const k = kept(p);
    const scale = e.across ? first.h / k.h : first.w / k.w;
    const r = e.across ? { x: at, y: 0, w: k.w * scale, h: first.h, scale } : { x: 0, y: at, w: first.w, h: k.h * scale, scale };
    at += e.across ? r.w : r.h;
    return r;
  });
  let w = e.across ? at : first.w;
  let h = e.across ? first.h : at;
  const shrink = Math.min(1, BIGGEST / Math.max(w, h));
  if (shrink < 1) {
    for (const r of rects) (r.x *= shrink), (r.y *= shrink), (r.w *= shrink), (r.h *= shrink), (r.scale *= shrink);
    w *= shrink;
    h *= shrink;
  }
  return { w: Math.max(1, Math.round(w)), h: Math.max(1, Math.round(h)), rects };
}

function canvasOf(w: number, h: number) {
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(w));
  c.height = Math.max(1, Math.round(h));
  return c;
}

/** The whole turned picture of a part at `scale`, with its blurred areas. */
export function basePicture(p: Part, blurs: Blur[], scale: number): HTMLCanvasElement {
  const t = turned(p);
  const out = canvasOf(t.w * scale, t.h * scale);
  const c = out.getContext("2d")!;
  c.imageSmoothingQuality = "high";
  c.save();
  c.translate(out.width / 2, out.height / 2);
  c.rotate((p.turn * Math.PI) / 2);
  if (p.flip) c.scale(-1, 1);
  const w = p.turn % 2 ? out.height : out.width;
  const h = p.turn % 2 ? out.width : out.height;
  c.drawImage(p.img, -w / 2, -h / 2, w, h);
  c.restore();
  const mine = blurs.filter((b) => b.part === p.key);
  if (!mine.length) return out;
  const clear = canvasOf(out.width, out.height);
  clear.getContext("2d")!.drawImage(out, 0, 0);
  for (const b of mine) {
    const x = Math.floor(b.x * out.width);
    const y = Math.floor(b.y * out.height);
    const bw = Math.ceil(b.w * out.width);
    const bh = Math.ceil(b.h * out.height);
    if (bw < 1 || bh < 1) continue;
    c.save();
    c.beginPath();
    if (b.round) c.ellipse(x + bw / 2, y + bh / 2, bw / 2, bh / 2, 0, 0, 2 * Math.PI);
    else c.rect(x, y, bw, bh);
    c.clip();
    // A third of the usual strength at 0, three times at 1.
    const much = Math.pow(3, 2 * Math.min(Math.max(b.amount ?? 0.5, 0), 1) - 1);
    if (b.pixel) {
      // About eight blocks along the shorter side, never finer than 1/40 of the picture.
      const cell = Math.max(Math.max(Math.min(bw, bh) / 8, Math.min(out.width, out.height) / 40) * much, 2);
      const small = canvasOf(Math.max(1, bw / cell), Math.max(1, bh / cell));
      const sc = small.getContext("2d")!;
      sc.imageSmoothingQuality = "medium";
      sc.drawImage(clear, x, y, bw, bh, 0, 0, small.width, small.height);
      c.imageSmoothingEnabled = false;
      c.drawImage(small, 0, 0, small.width, small.height, x, y, bw, bh);
    } else {
      const r = Math.max(Math.max(Math.min(out.width, out.height) / 45, Math.min(bw, bh) / 7) * much, 1.5);
      c.filter = `blur(${r}px)`;
      // Drawn a little bigger than the area, so its edges are as blurred as its middle.
      c.drawImage(clear, x - 2 * r, y - 2 * r, bw + 4 * r, bh + 4 * r, x - 2 * r, y - 2 * r, bw + 4 * r, bh + 4 * r);
    }
    c.restore();
  }
  return out;
}

let noise: HTMLCanvasElement | null = null;
function noiseTile() {
  if (noise) return noise;
  noise = canvasOf(160, 160);
  const c = noise.getContext("2d")!;
  const d = c.createImageData(160, 160);
  for (let i = 0; i < d.data.length; i += 4) {
    const v = Math.random() * 255;
    d.data[i] = v;
    d.data[i + 1] = v * 0.9;
    d.data[i + 2] = v * 0.7;
    d.data[i + 3] = 255;
  }
  c.putImageData(d, 0, 0);
  return noise;
}

const asJpeg = (c: HTMLCanvasElement, quality: number) =>
  new Promise<ImageBitmap>((done, fail) =>
    c.toBlob((b) => (b ? createImageBitmap(b).then(done, fail) : fail(new Error("this picture is too big"))), "image/jpeg", quality),
  );

/** Deep-fry: loud colours, grain, and the blocks of a picture saved too many times. */
async function fry(src: HTMLCanvasElement, amount: number): Promise<HTMLCanvasElement> {
  const a = Math.min(Math.max(amount, 0), 1);
  const out = canvasOf(src.width, src.height);
  const c = out.getContext("2d")!;
  c.filter = `saturate(${1 + 3.2 * a}) contrast(${1 + 1.1 * a}) brightness(${1 + 0.12 * a})`;
  c.drawImage(src, 0, 0);
  c.filter = "none";
  // A warm cast, then grain.
  c.globalCompositeOperation = "overlay";
  c.globalAlpha = 0.28 * a;
  c.fillStyle = "#ff5a00";
  c.fillRect(0, 0, out.width, out.height);
  c.globalAlpha = 0.5 * a;
  c.fillStyle = c.createPattern(noiseTile(), "repeat")!;
  c.fillRect(0, 0, out.width, out.height);
  c.globalCompositeOperation = "source-over";
  c.globalAlpha = 1;
  // Saved small and badly, then stretched back.
  const k = 1 - 0.45 * a;
  const small = canvasOf(out.width * k, out.height * k);
  small.getContext("2d")!.drawImage(out, 0, 0, small.width, small.height);
  const bad = await asJpeg(small, Math.max(0.04, 0.5 - 0.46 * a));
  c.imageSmoothingQuality = "low";
  c.drawImage(bad, 0, 0, out.width, out.height);
  bad.close();
  return out;
}

export const hasWords = (e: PictureEdit) => !!e.bar.text.trim() || e.texts.some((t) => t.text.trim());

/** The result's size: the stitched picture, the bar above it, and how much a small picture
 *  grows so its words are sharp (`k`). */
export function total(e: PictureEdit) {
  const l = layout(e);
  const bar = layBar(e.bar, l.w, l.h).height;
  let k = hasWords(e) && l.w < 600 ? Math.min(4, 600 / l.w) : 1;
  k = Math.min(k, BIGGEST / Math.max(l.w, l.h + bar));
  return { ...l, bar, k, outW: Math.max(1, Math.round(l.w * k)), outH: Math.max(1, Math.round((l.h + bar) * k)) };
}

/** The result at `scale` (1 = the stitched picture's own size; `total().k` when saving). */
export async function render(e: PictureEdit, scale = 1): Promise<HTMLCanvasElement> {
  const l = layout(e);
  const bar = layBar(e.bar, l.w, l.h).height;
  const out = canvasOf(l.w * scale, (l.h + bar) * scale);
  const top = Math.round(bar * scale);
  const c = out.getContext("2d")!;
  c.imageSmoothingQuality = "high";
  e.parts.forEach((p, i) => {
    const r = l.rects[i];
    const k = kept(p);
    // Never draw a part bigger than it is: the stretch happens once, on the result.
    const s = Math.min(1, r.scale * scale);
    const base = basePicture(p, e.blurs, s);
    c.drawImage(base, k.x * s, k.y * s, k.w * s, k.h * s, Math.round(r.x * scale), top + Math.round(r.y * scale), Math.ceil(r.w * scale), Math.ceil(r.h * scale));
  });
  if (bar || e.stickers.length || e.texts.some((t) => t.text.trim())) {
    c.setTransform(scale, 0, 0, scale, 0, 0);
    drawOn(c, l.w, l.h, e.bar, e.texts, e.stickers);
    c.setTransform(1, 0, 0, 1, 0, 0);
  }
  return e.fry > 0 ? fry(out, e.fry) : out;
}

/** The picture as a file: its bytes in base64 and the file ending. */
export async function encode(canvas: HTMLCanvasElement, jpeg: boolean): Promise<{ data: string; ext: string }> {
  const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, jpeg ? "image/jpeg" : "image/png", 0.92));
  if (!blob) throw new Error("this picture is too big to save");
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return { data: btoa(s), ext: jpeg ? "jpg" : "png" };
}

/** Load a picture so it can be drawn on a canvas and saved. */
export function loadPicture(src: string): Promise<HTMLImageElement> {
  return new Promise((done, fail) => {
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => done(img);
    img.onerror = () => fail(new Error("this picture can't be opened"));
    img.src = src;
  });
}
