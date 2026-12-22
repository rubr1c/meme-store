// Themes: each is a set of colours for the variables in app.css. The first one is what app.css
// holds by itself, so it sets nothing. The choice is kept in localStorage ("theme"), which the
// main window and the quick picker share, and the picker follows a change at once.

export interface Theme {
  id: string;
  name: string;
  light?: boolean;
  /** bg, bg-1, bg-2, bg-3, line, line-strong */
  surface: [string, string, string, string, string, string];
  /** text, text-2, text-3 */
  text: [string, string, string];
  /** accent, accent-hover, accent-fg (text on the accent), accent-text (the accent as text) */
  accent: [string, string, string, string];
  warn?: string;
  err?: string;
  /** Corner roundness in px (6 when left out). */
  radius?: number;
}

export const THEMES: Theme[] = [
  { id: "graphite", name: "Graphite", surface: ["#111214", "#191b1f", "#22252a", "#2a2e34", "#30343a", "#3b4047"], text: ["#e8e9e6", "#92989d", "#646a70"], accent: ["#b5f36b", "#c9ff89", "#151a10", "#c9ff89"] },
  { id: "discord", name: "Discord", radius: 8, surface: ["#313338", "#2b2d31", "#383a40", "#43464d", "#3f4147", "#4e5058"], text: ["#f2f3f5", "#b5bac1", "#80848e"], accent: ["#5865f2", "#6d78f5", "#ffffff", "#a5acff"], warn: "#f0b232", err: "#f23f43" },
  { id: "midnight", name: "Midnight", surface: ["#000000", "#0b0c0e", "#15171a", "#1d2024", "#23262b", "#30343a"], text: ["#e6e8eb", "#8b9198", "#5c6269"], accent: ["#4c9aff", "#74b0ff", "#04111f", "#74b0ff"] },
  { id: "ink", name: "Ink", surface: ["#101010", "#161616", "#202020", "#292929", "#2e2e2e", "#3d3d3d"], text: ["#ededed", "#969696", "#666666"], accent: ["#f2f2f2", "#ffffff", "#111111", "#ffffff"] },
  { id: "dracula", name: "Dracula", surface: ["#282a36", "#21222c", "#343746", "#3e4254", "#44475a", "#565a73"], text: ["#f8f8f2", "#a9adc4", "#6f7ba8"], accent: ["#bd93f9", "#cfb0ff", "#1a1326", "#cfb0ff"], warn: "#f1fa8c", err: "#ff5555" },
  { id: "nord", name: "Nord", surface: ["#2e3440", "#292e39", "#3b4252", "#434c5e", "#434c5e", "#4c566a"], text: ["#eceff4", "#a7b1c2", "#76829a"], accent: ["#88c0d0", "#9fd2e0", "#17232a", "#9fd2e0"], warn: "#ebcb8b", err: "#d0717b" },
  { id: "mocha", name: "Mocha", surface: ["#1e1e2e", "#181825", "#313244", "#3b3d52", "#3a3c50", "#45475a"], text: ["#cdd6f4", "#a6adc8", "#6c7086"], accent: ["#cba6f7", "#dbbfff", "#1e1433", "#dbbfff"], warn: "#f9e2af", err: "#f38ba8" },
  { id: "tokyo", name: "Tokyo Night", surface: ["#1a1b26", "#16161e", "#24283b", "#2f3549", "#292e42", "#3b4261"], text: ["#c0caf5", "#9aa5ce", "#5d6692"], accent: ["#7aa2f7", "#99b8ff", "#0f1630", "#99b8ff"], warn: "#e0af68", err: "#f7768e" },
  { id: "gruvbox", name: "Gruvbox", surface: ["#282828", "#1d2021", "#3c3836", "#504945", "#45403d", "#665c54"], text: ["#ebdbb2", "#a89984", "#7c6f64"], accent: ["#fabd2f", "#ffd35c", "#282112", "#fabd2f"], warn: "#fe8019", err: "#fb4934" },
  { id: "solarized", name: "Solarized", surface: ["#002b36", "#00242d", "#073642", "#0d4250", "#0f4451", "#1c5766"], text: ["#e4dfcc", "#93a1a1", "#657b83"], accent: ["#2aa198", "#35c0b5", "#00211f", "#35c0b5"], warn: "#b58900", err: "#dc5a4f" },
  { id: "rose", name: "Rosé Pine", surface: ["#191724", "#1f1d2e", "#26233a", "#312e4a", "#2e2a45", "#403d52"], text: ["#e0def4", "#908caa", "#6e6a86"], accent: ["#ebbcba", "#f6d3d1", "#2a1716", "#ebbcba"], warn: "#f6c177", err: "#eb6f92" },
  { id: "neon", name: "Neon", surface: ["#160d26", "#1e1233", "#2a1a47", "#352259", "#3a2760", "#4d3580"], text: ["#f4eaff", "#b59fd6", "#7d68a3"], accent: ["#ff4fd8", "#ff7ce3", "#2b0424", "#ff8ae6"], warn: "#ffd166", err: "#ff5c7a" },
  { id: "forest", name: "Forest", surface: ["#121a15", "#17211b", "#1f2c24", "#27382e", "#2b3b31", "#3a4f42"], text: ["#e3ece4", "#94a698", "#66776a"], accent: ["#6fd68b", "#8fe6a6", "#0c1f12", "#8fe6a6"] },
  { id: "ember", name: "Ember", surface: ["#171311", "#1e1916", "#29221e", "#332b26", "#3a302a", "#4a3e36"], text: ["#efe6df", "#a8998d", "#766a60"], accent: ["#ff8a4c", "#ffa573", "#2a1206", "#ffa573"] },
  { id: "ocean", name: "Ocean", surface: ["#0d1620", "#111d29", "#182838", "#1f3346", "#233a4f", "#2f4d68"], text: ["#e1ecf5", "#8da3b6", "#5f7689"], accent: ["#38d0c8", "#62e2db", "#052220", "#62e2db"] },
  { id: "paper", name: "Paper", light: true, surface: ["#f3f4f1", "#fbfbf9", "#e9ebe6", "#dee1da", "#d6d9d1", "#bfc3ba"], text: ["#1b1d1a", "#5b615a", "#8a9087"], accent: ["#3f8f1f", "#357a1a", "#ffffff", "#2f7513"], warn: "#946600", err: "#c0392b" },
  { id: "discord-light", name: "Discord Light", light: true, radius: 8, surface: ["#ffffff", "#f2f3f5", "#e3e5e8", "#d4d7dc", "#d9dbdf", "#c4c9ce"], text: ["#060607", "#4e5058", "#80848e"], accent: ["#5865f2", "#4752c4", "#ffffff", "#4752c4"], warn: "#a56a00", err: "#da373c" },
  { id: "latte", name: "Latte", light: true, surface: ["#eff1f5", "#e6e9ef", "#dce0e8", "#ccd0da", "#ccd0da", "#bcc0cc"], text: ["#4c4f69", "#6c6f85", "#9ca0b0"], accent: ["#8839ef", "#7527d9", "#ffffff", "#8839ef"], warn: "#b8730f", err: "#d20f39" },
  { id: "sakura", name: "Sakura", light: true, surface: ["#fdf3f5", "#fff9fa", "#f8e4e9", "#f1d5dc", "#edd0d8", "#deb7c2"], text: ["#3b2228", "#7a5861", "#a98b93"], accent: ["#d6457a", "#bd3468", "#ffffff", "#bd3468"], warn: "#9a6500", err: "#c0392b" },
];

const KEY = "theme";
const VARS = ["bg", "bg-1", "bg-2", "bg-3", "line", "line-strong", "text", "text-2", "text-3", "accent", "accent-hover", "accent-fg", "accent-text", "accent-soft", "accent-line", "warn", "err", "err-soft", "radius", "radius-sm", "scrim", "shadow", "thumb", "thumb-hover"];

export const themeById = (id: string | null) => THEMES.find((t) => t.id === id) ?? THEMES[0];
export const savedTheme = () => themeById(localStorage.getItem(KEY)).id;

/** Show a theme (without keeping it). */
export function applyTheme(id: string) {
  const t = themeById(id);
  const root = document.documentElement;
  for (const v of VARS) root.style.removeProperty(`--${v}`);
  root.dataset.theme = t.id;
  root.style.colorScheme = t.light ? "light" : "dark";
  if (t === THEMES[0]) return;
  const set = (name: string, value: string) => root.style.setProperty(`--${name}`, value);
  ["bg", "bg-1", "bg-2", "bg-3", "line", "line-strong"].forEach((n, i) => set(n, t.surface[i]));
  ["text", "text-2", "text-3"].forEach((n, i) => set(n, t.text[i]));
  ["accent", "accent-hover", "accent-fg", "accent-text"].forEach((n, i) => set(n, t.accent[i]));
  set("accent-soft", `color-mix(in srgb, ${t.accent[0]} ${t.light ? 12 : 10}%, transparent)`);
  set("accent-line", `color-mix(in srgb, ${t.accent[0]} ${t.light ? 60 : 45}%, transparent)`);
  if (t.warn) set("warn", t.warn);
  if (t.err) {
    set("err", t.err);
    set("err-soft", `color-mix(in srgb, ${t.err} 12%, transparent)`);
  }
  if (t.radius) {
    set("radius", `${t.radius}px`);
    set("radius-sm", `${Math.max(3, t.radius - 3)}px`);
  }
  set("thumb", t.surface[4]);
  set("thumb-hover", t.surface[5]);
  if (t.light) {
    set("scrim", "rgba(30, 32, 38, 0.38)");
    set("shadow", "rgba(30, 32, 38, 0.22)");
  }
}

/** Keep a theme and show it. */
export function setTheme(id: string) {
  localStorage.setItem(KEY, themeById(id).id);
  applyTheme(id);
}

/** Show the saved theme, and follow it when another window changes it. */
export function startTheme() {
  applyTheme(savedTheme());
  window.addEventListener("storage", (e) => {
    if (e.key === KEY) applyTheme(savedTheme());
  });
  // The picker is hidden most of the time; make sure it is right when it comes up.
  window.addEventListener("focus", () => {
    if (document.documentElement.dataset.theme !== savedTheme()) applyTheme(savedTheme());
  });
}
