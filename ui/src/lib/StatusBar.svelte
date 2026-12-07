<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";
  import { formatBytes } from "./api";

  const labels: Record<string, string> = { thumb: "thumbnails", ocr: "reading text", download: "downloading", download_big: "downloading big files", refetch: "re-downloading", upload: "uploading", fetch: "downloading links" };

  let pending = $derived(store.jobStats.filter((s) => s.queued + s.running > 0));
  let failed = $derived(store.jobStats.reduce((n, s) => n + s.failed, 0));
  let imp = $derived(store.importProgress);
</script>

<footer>
  <span>{store.total.toLocaleString()} shown</span>
  {#if store.info}
    <span class="faint">· {store.info.stats.items.toLocaleString()} memes · {formatBytes(store.info.stats.bytes)}</span>
    {#if !store.info.ffmpeg}
      <span class="warn" title="Install ffmpeg and put it on PATH to get video thumbnails"><Icon name="alert" size={12} />ffmpeg not found</span>
    {/if}
  {/if}

  <div class="spacer"></div>

  {#if imp?.running}
    <span class="job">
      Importing {imp.done.toLocaleString()}/{imp.total.toLocaleString()}
      <span class="bar"><span style:width="{imp.total ? (imp.done / imp.total) * 100 : 0}%"></span></span>
      <span class="faint ellipsis">{imp.current}</span>
    </span>
  {/if}
  {#if store.discord?.sync.running}
    <span class="job"><span class="spin"></span>Discord: {store.discord.sync.phase.toLowerCase()} {store.discord.sync.channel}</span>
  {/if}
  {#each pending as s (s.kind)}
    <span class="job"><span class="spin"></span>{labels[s.kind] ?? s.kind}: {(s.queued + s.running).toLocaleString()} left</span>
  {/each}
  <button class="ghost link" class:bad={failed > 0} onclick={() => (store.showJobs = true)}>
    {#if failed}<Icon name="alert" size={12} />{failed} failed{:else}Jobs{/if}
  </button>
</footer>

<style>
  footer {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 4px 12px;
    background: var(--bg-1);
    border-top: 1px solid var(--line);
    font-size: 12px;
    color: var(--text-2);
    height: 30px;
  }
  .spacer {
    flex: 1;
  }
  .job {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .bar {
    width: 120px;
    height: 5px;
    background: var(--bg-3);
    border-radius: 3px;
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .ellipsis {
    max-width: 200px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .spin {
    width: 10px;
    height: 10px;
    border: 2px solid var(--text-3);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .warn {
    color: var(--warn);
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .link {
    padding: 2px 8px;
    font-size: 12px;
    color: var(--text-2);
  }
  .link.bad {
    color: var(--err);
  }
  footer > span:first-child {
    font-family: var(--mono);
    font-size: 11px;
  }
</style>
