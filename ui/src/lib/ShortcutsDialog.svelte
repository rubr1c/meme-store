<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";

  const groups: { title: string; keys: [string, string][] }[] = [
    {
      title: "Library",
      keys: [
        ["Ctrl+C", "Copy (paste in Discord to attach it)"],
        ["Ctrl+Shift+C", "Copy as a picture (for apps that don't take files)"],
        ["L", "Copy Discord link"],
        ["Ctrl+V", "Paste in files, a link or a picture"],
        ["T", "Tags"],
        ["Shift+T", "Tag mode: tag the memes shown one by one"],
        ["E", "Edit a video, GIF or picture (several pictures: stitch them)"],
        ["C", "Add text (makes a new meme)"],
        ["F", "Favorite"],
        ["P", "Pin to the top of the quick picker"],
        ["M", "Move to a folder"],
        ["A", "Add to more folders"],
        ["Del", "Move to trash (in the Trash: delete for good)"],
        ["Enter", "Open the viewer"],
        ["Ctrl+A", "Select all"],
        ["Ctrl+click", "Pick several memes"],
        ["Shift+click", "Everything in between"],
        ["Ctrl+arrows, Ctrl+Space", "Move without selecting, then tick"],
        ["Ctrl+scroll", "Bigger / smaller memes"],
        ["/ or Ctrl+F", "Search"],
        ["Ctrl+,", "Settings"],
        ["?", "This list"],
        ["Esc", "Clear the selection"],
      ],
    },
    {
      title: "Viewer",
      keys: [
        ["← →", "Previous / next"],
        ["Wheel, + −", "Zoom (0 fits it again)"],
        ["Double-click", "Actual size / fit"],
        ["Space", "Play / pause a video"],
        [",", "One frame back (pauses)"],
        [".", "One frame forward"],
        ["[ ]", "Slower / faster"],
        ["I", "Text, tags and folders"],
        ["E", "Edit the video or GIF"],
        ["C", "Add text"],
        ["Esc", "Close"],
      ],
    },
    {
      title: "Video and GIF editor",
      keys: [
        ["Drag a clip's ends", "Trim it"],
        ["Space", "Play / pause"],
        ["← →", "One frame (Shift: 1 second)"],
        ["S", "Split at the playhead"],
        ["F", "Freeze the frame at the playhead"],
        ["Del", "Delete the selected clip (the rest closes up)"],
        ["Q / W", "Trim the clip up to / from the playhead"],
        ["M", "Sound on / off"],
        ["Ctrl+scroll", "Zoom the timeline"],
        ["Ctrl+Z / Ctrl+Y", "Undo / redo"],
        ["Ctrl+S", "Save as a new meme (the original stays)"],
        ["Ctrl+Shift+S", "Replace the original (it goes to the trash)"],
      ],
    },
    {
      title: "Picture editor",
      keys: [
        ["Double-click", "A picture in the grid opens here; on the picture it adds a text there"],
        ["T", "Add a text"],
        ["C", "Crop"],
        ["B / P", "Blur / pixelate: drag over what to hide"],
        ["S", "Sticker: another picture on top"],
        ["Del", "Remove the selected text, sticker or area"],
        ["Ctrl+Z / Ctrl+Y", "Undo / redo"],
        ["Ctrl+S", "Save as a new meme (the original stays)"],
        ["Ctrl+Shift+S", "Replace the original (it goes to the trash)"],
      ],
    },
    {
      title: "Add text",
      keys: [
        ["Drag a text", "Move it (its corner: resize, its side: line width)"],
        ["Del", "Remove the selected text"],
        ["Ctrl+Enter", "Save as a new meme and copy it"],
        ["Ctrl+S", "Save as a new meme"],
        ["Esc", "Close"],
      ],
    },
    {
      title: "Quick picker (Ctrl+Shift+Space from any app)",
      keys: [
        ["Enter", "Paste the Discord link (GIFs: what the app you came from plays)"],
        ["Shift+Enter", "Paste the file"],
        ["Alt+Enter", "Paste it as a picture"],
        ["Ctrl+Enter", "Paste a video as a GIF"],
        ["Tab", "All / Favorites / GIFs / Videos / Pictures / Text / Sounds / Find GIFs"],
        ["Ctrl+P", "Pin the meme to the top, or unpin it"],
        ["Ctrl+Space", "Play or stop a sound"],
        ["Ctrl+F", "Find GIFs: star or unstar the GIF"],
        ["Arrows", "Move"],
        ["Esc", "Clear, then close"],
      ],
    },
  ];
</script>

<svelte:window onkeydown={(e) => (e.key === "Escape" || e.key === "?") && (e.preventDefault(), (store.showShortcuts = false))} />

<div class="modal-backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.showShortcuts = false)}>
  <div class="modal wide" role="dialog" aria-label="Keyboard shortcuts">
    <div class="modal-head">
      <h3>Keyboard shortcuts</h3>
      <button class="ghost icon" onclick={() => (store.showShortcuts = false)} title="Close (Esc)" aria-label="Close"><Icon name="x" /></button>
    </div>
    <div class="modal-body cols">
      {#each groups as g (g.title)}
        <section>
          <div class="eyebrow">{g.title}</div>
          <dl>
            {#each g.keys as [k, what] (k + what)}
              <dt>{#each k.length > 1 ? k.split(", ") : [k] as part, i (part)}{#if i}<span class="faint"> , </span>{/if}<kbd>{part}</kbd>{/each}</dt>
              <dd>{what}</dd>
            {/each}
          </dl>
        </section>
      {/each}
    </div>
  </div>
</div>

<style>
  .wide {
    width: 860px;
  }
  .cols {
    display: grid;
    grid-template-columns: 1.15fr 1fr;
    gap: 8px 28px;
  }
  section:first-child {
    grid-row: span 2;
  }
  .eyebrow {
    margin: 6px 0 10px;
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 7px 14px;
    margin: 0 0 14px;
    align-items: baseline;
  }
  dt {
    white-space: nowrap;
  }
  dd {
    margin: 0;
    color: var(--text-2);
  }
</style>
