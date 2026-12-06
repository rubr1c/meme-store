// Pointer-based drag of memes (and folders) onto sidebar folders. HTML5 drag-and-drop is
// unavailable on Windows while the window accepts dropped files from Explorer.
//
// Memes: drop = move (out of the folder being viewed), Ctrl+drop = also add to that folder.
// Folders: drop on another folder = put inside it, drop on the "Folders" heading = top level.
import { api } from "./api";
import { actions, store, toast } from "./store.svelte";

export const dragState = $state({
  active: false,
  kind: "items" as "items" | "folder",
  ids: [] as number[],
  x: 0,
  y: 0,
  /** data-drop-folder of the target under the pointer: a folder id, "none" (Unfiled) or "root". */
  overFolder: null as string | null,
  /** Ctrl held: add to the folder instead of moving. */
  copy: false,
});

let pending: { kind: "items" | "folder"; ids: number[]; x: number; y: number } | null = null;
let justDragged = false;

function targetAt(x: number, y: number): string | null {
  const el = document.elementFromPoint(x, y)?.closest("[data-drop-folder]") as HTMLElement | null;
  const t = el?.dataset.dropFolder ?? null;
  if (t == null) return null;
  // Folders can't be dropped on "Unfiled"; memes can't be dropped on the heading.
  if (dragState.kind === "folder" && t === "none") return null;
  if (dragState.kind === "items" && t === "root") return null;
  if (dragState.kind === "folder" && t === String(dragState.ids[0])) return null;
  return t;
}

function onMove(e: PointerEvent) {
  if (pending && !dragState.active) {
    if (Math.hypot(e.clientX - pending.x, e.clientY - pending.y) < 8) return;
    dragState.active = true;
    dragState.kind = pending.kind;
    dragState.ids = pending.ids;
  }
  if (!dragState.active) return;
  dragState.x = e.clientX;
  dragState.y = e.clientY;
  dragState.copy = e.ctrlKey;
  dragState.overFolder = targetAt(e.clientX, e.clientY);
}

function onKey(e: KeyboardEvent) {
  if (!dragState.active) return;
  if (e.key === "Escape") {
    dragState.overFolder = null;
    finish();
  } else if (e.key === "Control") {
    dragState.copy = e.type === "keydown";
  }
}

function finish() {
  window.removeEventListener("pointermove", onMove);
  window.removeEventListener("pointerup", onUp);
  window.removeEventListener("keydown", onKey, true);
  window.removeEventListener("keyup", onKey, true);
  if (dragState.active) {
    justDragged = true;
    setTimeout(() => (justDragged = false), 0);
  }
  pending = null;
  dragState.active = false;
  dragState.overFolder = null;
}

function onUp() {
  const { active, kind, ids, overFolder, copy } = dragState;
  finish();
  if (!active || overFolder == null) return;
  if (kind === "items") {
    if (overFolder === "none") actions.moveTo(ids, null);
    else if (copy) actions.addToFolders(ids, [Number(overFolder)]);
    else actions.moveTo(ids, Number(overFolder));
  } else {
    const target = overFolder === "root" ? null : Number(overFolder);
    const folder = store.folderById.get(ids[0]);
    if (!folder || folder.parent_id === target) return;
    api
      .moveFolder(ids[0], target)
      .then(() => {
        toast(`Moved “${folder.name}” into ${target == null ? "the top level" : store.folderPath(target)}`, "success");
        return store.refreshSidebar();
      })
      .catch((e) => toast(String(e), "error"));
  }
}

function begin(e: PointerEvent, kind: "items" | "folder", ids: number[]) {
  if (e.button !== 0 || !ids.length) return;
  pending = { kind, ids, x: e.clientX, y: e.clientY };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("keydown", onKey, true);
  window.addEventListener("keyup", onKey, true);
}

/** Call on pointerdown over a grid tile. */
export function startDrag(e: PointerEvent, id: number) {
  begin(e, "items", store.targetIds(id));
}

/** Call on pointerdown over a sidebar folder. */
export function startFolderDrag(e: PointerEvent, folderId: number) {
  begin(e, "folder", [folderId]);
}

/** True right after a drag finished, so the click that follows can be ignored. */
export function wasDragging(): boolean {
  return justDragged;
}

/** Text for the floating label next to the pointer. */
export function dragLabel(): string {
  const n = dragState.ids.length;
  const what = n === 1 ? "1 meme" : `${n} memes`;
  const t = dragState.overFolder;
  if (dragState.kind === "folder") {
    const name = store.folderById.get(dragState.ids[0])?.name ?? "folder";
    if (t == null) return `Move “${name}” — drop on a folder`;
    return `Put “${name}” in ${t === "root" ? "the top level" : store.folderPath(Number(t))}`;
  }
  if (t == null) return `${dragState.copy ? "Add" : "Move"} ${what} — drop on a folder${dragState.copy ? "" : " (hold Ctrl to add instead)"}`;
  if (t === "none") return store.folderId == null ? `Take ${what} out of all folders` : `Take ${what} out of ${store.folderPath(store.folderId)}`;
  return `${dragState.copy ? "Add" : "Move"} ${what} to ${store.folderPath(Number(t))}`;
}
