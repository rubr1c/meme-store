/** Times typed into "From a link…": `83`, `83.5`, `1:23`, `1:02:03`, `1m23s`, `1h2m`, `90s`. */

/** Milliseconds, `null` for an empty box, `undefined` for something that isn't a time. */
export function parseTime(text: string): number | null | undefined {
  const s = text.trim().toLowerCase();
  if (!s) return null;
  let secs: number;
  if (/^\d+(\.\d+)?$/.test(s)) secs = Number(s);
  else if (/^\d+(:\d{1,2}){1,2}(\.\d+)?$/.test(s)) {
    const parts = s.split(":").map(Number);
    if (parts.slice(1).some((p) => p >= 60)) return undefined;
    secs = parts.reduce((total, p) => total * 60 + p, 0);
  } else {
    const m = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+(?:\.\d+)?)s?)?$/.exec(s);
    if (!m || !(m[1] || m[2] || m[3])) return undefined;
    secs = Number(m[1] ?? 0) * 3600 + Number(m[2] ?? 0) * 60 + Number(m[3] ?? 0);
  }
  return Number.isFinite(secs) ? Math.round(secs * 1000) : undefined;
}

/** `1:23`, `1:02:03`, `0:07.5`. */
export function formatTime(ms: number): string {
  const total = Math.floor(ms / 1000);
  const tenth = Math.floor((ms % 1000) / 100);
  const frac = tenth ? `.${tenth}` : "";
  const sec = String(total % 60).padStart(2, "0");
  if (total >= 3600) return `${Math.floor(total / 3600)}:${String(Math.floor(total / 60) % 60).padStart(2, "0")}:${sec}${frac}`;
  return `${Math.floor(total / 60)}:${sec}${frac}`;
}

/** The start time a link carries (`?t=83`, `&t=1m23s`, `&start=83`, `#t=83`), in ms. */
export function startInLink(text: string): number | null {
  const m = /[?&#](?:t|start|time_continue)=([0-9hms.]+)/i.exec(text);
  if (!m) return null;
  const ms = parseTime(m[1]);
  return ms ? ms : null;
}
