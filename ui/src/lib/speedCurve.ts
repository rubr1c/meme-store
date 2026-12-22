// The editor's speed curve: points of (second in the original, speed) with a smooth rise or fall
// between two points, and the same speed before the first and after the last. The app renders
// the same line (crates/media/src/edit.rs, `speed_at`), so keep the two in step.

export type SpeedPoint = { t: number; v: number };

export const SLOWEST = 0.25;
export const FASTEST = 4;

/** The speed at second `t` of the original. `points` are in order of time. */
export function speedAt(points: SpeedPoint[], t: number): number {
  if (!points.length) return 1;
  if (t <= points[0].t) return points[0].v;
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1];
    const b = points[i];
    if (t > b.t) continue;
    const u = Math.min(1, Math.max(0, (t - a.t) / Math.max(1e-9, b.t - a.t)));
    const k = u * u * (3 - 2 * u);
    return Math.exp(Math.log(a.v) + (Math.log(b.v) - Math.log(a.v)) * k);
  }
  return points[points.length - 1].v;
}

/** How long clips of the original (seconds) play along the curve. A clip with `hold` is a freeze
 *  frame: the picture at `a` for that long, at the speed of that place. */
export function playLength(clips: { a: number; b: number; hold?: number }[], points: SpeedPoint[]): number {
  let out = 0;
  for (const c of clips) {
    if (c.hold) {
      out += c.hold / speedAt(points, c.a);
      continue;
    }
    const n = Math.min(4000, Math.max(1, Math.ceil((c.b - c.a) / 0.02)));
    const dt = (c.b - c.a) / n;
    for (let i = 0; i < n; i++) out += dt / speedAt(points, c.a + (i + 0.5) * dt);
  }
  return out;
}
