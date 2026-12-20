<script lang="ts">
  import { onMount } from "svelte";
  import { formatTime, parseTime, startInLink } from "./clipTime";

  let { onDone }: { onDone: (r: { text: string; clip: { start_ms: number | null; end_ms: number | null } | null } | null) => void } = $props();

  let text = $state("");
  let from = $state("");
  let to = $state("");
  /** The start box holds what the link itself said, not something typed. */
  let fromIsLinks = $state(false);
  let input: HTMLInputElement | undefined = $state();

  onMount(() => input?.focus());

  // A link that points at a moment (YouTube's "copy link at current time") fills in the start.
  $effect(() => {
    const at = startInLink(text);
    if (at != null && (!from || fromIsLinks)) {
      from = formatTime(at);
      fromIsLinks = true;
    } else if (at == null && fromIsLinks) {
      from = "";
      fromIsLinks = false;
    }
  });

  let start = $derived(parseTime(from));
  let end = $derived(parseTime(to));
  let problem = $derived(
    start === undefined || end === undefined
      ? "Write a time like 1:23 or 83 (seconds)"
      : start != null && end != null && end <= start
        ? "The end has to be after the start"
        : "",
  );
  let part = $derived(!problem && ((start ?? 0) > 0 || end != null));

  function submit() {
    if (!text.trim() || problem) return;
    onDone({ text, clip: part ? { start_ms: start ?? null, end_ms: end ?? null } : null });
  }
</script>

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && onDone(null)}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form
    class="dialog"
    onsubmit={(e) => {
      e.preventDefault();
      submit();
    }}
    onkeydown={(e) => e.key === "Escape" && onDone(null)}
  >
    <h3>Download from a link</h3>
    <p class="muted">
      X / Twitter, YouTube (videos and Shorts), Instagram, TikTok, Reddit and most other video sites, plus direct picture and video
      links. Paste several links to get them all. The meme lands in the folder you're viewing and goes to the vault like any new meme.
    </p>
    <input type="text" bind:this={input} bind:value={text} placeholder="https://x.com/someone/status/…" aria-label="Link" />

    <div class="part">
      <span class="muted">Only a part</span>
      <label>from <input class="time" type="text" bind:value={from} oninput={() => (fromIsLinks = false)} placeholder="start" aria-label="Start time" /></label>
      <label>to <input class="time" type="text" bind:value={to} placeholder="end" aria-label="End time" /></label>
    </div>
    {#if problem}
      <p class="hint bad">{problem}</p>
    {:else if part}
      <p class="hint muted">
        Keeps {start ? `from ${formatTime(start)}` : "from the start"}
        {end != null ? `to ${formatTime(end)}` : "to the end"}{end != null ? ` (${formatTime(end - (start ?? 0))} long)` : ""}. Video
        sites send only that part, so a long video stays a short download.
      </p>
    {:else}
      <p class="hint faint">Leave both empty for the whole video. Times look like 1:23 or 83.</p>
    {/if}

    <div class="buttons">
      <button type="button" onclick={() => onDone(null)}>Cancel</button>
      <button type="submit" class="primary" disabled={!text.trim() || !!problem}>{part ? "Download the part" : "Download"}</button>
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(8, 9, 10, 0.62);
    display: grid;
    place-items: center;
    z-index: 150;
  }
  .dialog {
    width: 440px;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 18px;
    box-shadow: 0 16px 48px rgba(0, 0, 0, 0.45);
  }
  h3 {
    margin: 0 0 8px;
    font-size: 16px;
  }
  p {
    margin: 0 0 12px;
  }
  input[type="text"] {
    width: 100%;
  }
  .part {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-top: 12px;
  }
  .part label {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
  }
  .part input.time {
    width: 76px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .hint {
    margin: 8px 0 0;
    font-size: 12px;
    min-height: 2.6em;
  }
  .bad {
    color: var(--err);
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 12px;
  }
</style>
