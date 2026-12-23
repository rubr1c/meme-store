// Laying out and drawing the words of the meme maker. The preview and the saved meme are drawn
// by the same code, so they are the same picture.

export type Style = "classic" | "clean" | "label";
export type MemeText = {
  id: number;
  text: string;
  /** The middle, across (0..1 of the picture's width). */
  x: number;
  /** Where its top, middle or bottom (see `anchor`) is, 0..1 of the picture's height. */
  y: number;
  anchor: "top" | "mid" | "bottom";
  /** How wide a line may get, 0..1 of the picture's width. */
  w: number;
  /** Letter size, as a part of the picture's shorter side. */
  size: number;
  style: Style;
  color: string;
};
export type Bar = { text: string; dark: boolean; size: number };
export type Laid = { lines: string[]; font: number; line: number; width: number; top: number; height: number; cx: number };

const IMPACT = `Impact, "Haettenschweiler", "Arial Black", "Segoe UI Emoji", sans-serif`;
const CLEAN = `"Segoe UI Variable Display", "Segoe UI", Arial, "Segoe UI Emoji", sans-serif`;
const fontOf = (style: Style, px: number) => (style === "classic" ? `${px}px ${IMPACT}` : `700 ${px}px ${CLEAN}`);
const shown = (t: MemeText) => (t.style === "classic" ? t.text.toUpperCase() : t.text);

const ruler = document.createElement("canvas").getContext("2d")!;

/** Break text into lines that fit; one long word is never cut (see `fitting`). */
function wrap(text: string, max: number): string[] {
  const lines: string[] = [];
  for (const part of text.replace(/\s+$/, "").split("\n")) {
    let line = "";
    for (const word of part.split(/\s+/).filter(Boolean)) {
      const next = line ? `${line} ${word}` : word;
      if (line && ruler.measureText(next).width > max) {
        lines.push(line);
        line = word;
      } else line = next;
    }
    lines.push(line);
  }
  return lines;
}

/** The lines at `px`, or smaller when a word is too wide or it all gets too tall. */
function fitting(text: string, style: Style, px: number, max: number, maxHeight: number, spacing: number) {
  for (;;) {
    ruler.font = fontOf(style, px);
    const lines = wrap(text, max);
    const widest = Math.max(0, ...lines.map((l) => ruler.measureText(l).width));
    if (px <= 6 || (widest <= max && lines.length * px * spacing <= maxHeight)) return { lines, px };
    px *= 0.94;
  }
}

/** Where a text goes on a picture of `w` × `h`. */
export function layText(t: MemeText, w: number, h: number): Laid {
  const spacing = t.style === "label" ? 1.36 : t.style === "classic" ? 1.12 : 1.2;
  const { lines, px } = fitting(shown(t), t.style, t.size * Math.min(w, h), t.w * w, h * 0.96, spacing);
  const height = lines.length * px * spacing;
  const y = t.y * h;
  const top = t.anchor === "top" ? y : t.anchor === "bottom" ? y - height : y - height / 2;
  return { lines, font: px, line: px * spacing, width: t.w * w, top, height, cx: t.x * w };
}

/** The caption bar's lines and height (even, as videos need) above a picture of width `w`. */
export function layBar(b: Bar, w: number, h: number) {
  if (!b.text.trim()) return { lines: [] as string[], font: 0, line: 0, height: 0 };
  const pad = w * 0.04;
  const { lines, px } = fitting(b.text.trim(), "clean", w * 0.068 * b.size, w - 2 * pad, Math.max(w, h) * 1.5, 1.28);
  return { lines, font: px, line: px * 1.28, height: Math.ceil((lines.length * px * 1.28 + 2 * pad) / 2) * 2 };
}

const rtl = (s: string) => /^[^A-Za-z\u00c0-\u024f]*[\u0590-\u08ff\ufb1d-\ufefc]/.test(s);
const isDark = (hex: string) => {
  const n = parseInt(hex.slice(1), 16);
  return 0.3 * (n >> 16) + 0.59 * ((n >> 8) & 255) + 0.11 * (n & 255) < 140;
};

function drawText(c: CanvasRenderingContext2D, t: MemeText, w: number, h: number) {
  if (!t.text.trim()) return;
  const l = layText(t, w, h);
  c.font = fontOf(t.style, l.font);
  l.lines.forEach((line, i) => {
    if (!line) return;
    const y = l.top + l.line * (i + 0.5);
    c.direction = rtl(line) ? "rtl" : "ltr";
    if (t.style === "label") {
      const bw = c.measureText(line).width + l.font * 0.6;
      c.fillStyle = t.color;
      c.beginPath();
      c.roundRect(l.cx - bw / 2, y - l.line / 2, bw, l.line + 0.5, l.font * 0.2);
      c.fill();
      c.fillStyle = isDark(t.color) ? "#fff" : "#000";
      c.fillText(line, l.cx, y);
      return;
    }
    if (t.style === "classic") {
      c.lineJoin = "round";
      c.lineWidth = l.font * 0.15;
      c.strokeStyle = isDark(t.color) ? "#fff" : "#000";
      c.strokeText(line, l.cx, y);
    } else {
      c.shadowColor = isDark(t.color) ? "rgba(255,255,255,.75)" : "rgba(0,0,0,.75)";
      // Shadows ignore the canvas' scale.
      c.shadowBlur = l.font * 0.22 * c.getTransform().a;
    }
    c.fillStyle = t.color;
    c.fillText(line, l.cx, y);
    c.shadowColor = "transparent";
  });
}

/** Draw all the words for a picture of `w` × `h`; `scale` makes it smaller for the preview. */
/** A picture laid on the meme: its middle (`x`, `y`) and width `w` are parts of the meme's
 *  width and height; `ratio` is its height over its width. */
export interface Sticker {
  id: number;
  name: string;
  img: CanvasImageSource;
  x: number;
  y: number;
  w: number;
  ratio: number;
}

/** Where a sticker is on a meme of `w` × `h` pixels. */
export function laySticker(s: Sticker, w: number, h: number) {
  const width = s.w * w;
  const height = width * s.ratio;
  return { left: s.x * w - width / 2, top: s.y * h - height / 2, width, height };
}

/** Draw the bar, the stickers and the words onto a picture that is already there: the bar
 *  takes the top, the picture of `w` x `h` lies under it. The context's scale is kept. */
export function drawOn(c: CanvasRenderingContext2D, w: number, h: number, bar: Bar, texts: MemeText[], stickers: Sticker[] = []) {
  const b = layBar(bar, w, h);
  c.save();
  c.textAlign = "center";
  c.textBaseline = "middle";
  if (b.height) {
    c.fillStyle = bar.dark ? "#000" : "#fff";
    c.fillRect(0, 0, w, b.height);
    c.fillStyle = bar.dark ? "#fff" : "#000";
    c.font = fontOf("clean", b.font);
    const top = (b.height - b.lines.length * b.line) / 2;
    b.lines.forEach((line, i) => {
      c.direction = rtl(line) ? "rtl" : "ltr";
      c.fillText(line, w / 2, top + b.line * (i + 0.5));
    });
  }
  // Words on the picture never run into the bar.
  c.beginPath();
  c.rect(0, b.height, w, h);
  c.clip();
  c.translate(0, b.height);
  // Stickers lie under the words.
  c.imageSmoothingQuality = "high";
  for (const s of stickers) {
    const at = laySticker(s, w, h);
    c.drawImage(s.img, at.left, at.top, at.width, at.height);
  }
  for (const t of texts) drawText(c, t, w, h);
  c.restore();
}

export function draw(canvas: HTMLCanvasElement, w: number, h: number, bar: Bar, texts: MemeText[], scale = 1, stickers: Sticker[] = []) {
  const b = layBar(bar, w, h);
  canvas.width = Math.max(1, Math.round(w * scale));
  canvas.height = Math.max(1, Math.round((h + b.height) * scale));
  const c = canvas.getContext("2d")!;
  c.setTransform(scale, 0, 0, scale, 0, 0);
  drawOn(c, w, h, bar, texts, stickers);
}

/** The size the meme gets: small ones grow so the words are sharp, giant ones shrink. */
export function outputSize(w: number, h: number, kind: string) {
  const want = kind === "image" ? 600 : 320;
  let k = w < want ? Math.min(4, want / w) : 1;
  if (Math.max(w, h) * k > 8000) k = 8000 / Math.max(w, h);
  const side = (n: number) => (kind === "video" ? Math.max(2, Math.round((n * k) / 2) * 2) : Math.max(1, Math.round(n * k)));
  return { w: side(w), h: side(h) };
}
