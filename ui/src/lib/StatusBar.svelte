<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";
  import { formatBytes } from "./api";

  const labels: Record<string, string> = { thumb: "thumbnails", ocr: "reading text", download: "downloading", download_big: "downloading big files", refetch: "re-downloading", upload: "uploading", fetch: "downloading links" };

  let pending = $derived(store.jobStats.filter((s) => s.queued + s.running > 0));
  let failed = $derived(store.jobStats.reduce((n, s) => n + s.failed, 0));
  let imp = $derived(store.importProgress);
  let up = $derived(store.upload);
  let uploadsLeft = $derived(store.jobStats.find((s) => s.kind === "upload"));

  function timeLeft(bytes: number, rate: number) {
    if (rate < 1024) return "";
    const s = Math.round(bytes / rate);
    return s < 60 ? `${s} s left` : `${Math.floor(s / 60)} min ${s % 60} s left`;
  }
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
  {#if up?.shrinking}
    <span class="job" title="{up.name} is over Discord's upload limit, so a smaller copy goes to the vault. Your file stays as it is.">
      <span class="spin"></span>Making a smaller copy for Discord
      <span class="faint ellipsis name">{up.name}</span>
    </span>
  {:else if up}
    {@const pct = up.total ? Math.min(100, (up.sent / up.total) * 100) : 0}
    {@const more = (uploadsLeft?.queued ?? 0) + (uploadsLeft?.running ?? 0) - 1}
    <span class="job" title="Uploading {up.name} to the Discord vault">
      Uploading
      <span class="faint ellipsis name">{up.name}</span>
      <span class="bar"><span style:width="{pct}%"></span></span>
      <span class="num">{Math.floor(pct)}%</span>
      {#if up.sent >= up.total}
        <span class="faint">waiting for Discord…</span>
      {:else}
        <span class="faint num">{formatBytes(up.sent)} / {formatBytes(up.total)}{up.rate >= 1024 ? ` · ${formatBytes(up.rate)}/s · ${timeLeft(up.total - up.sent, up.rate)}` : ""}</span>
      {/if}
      {#if more > 0}<span class="faint">+{more} more</span>{/if}
    </span>
  {/if}
  {#each pending as s (s.kind)}
    {#if !(up && s.kind === "upload")}
      <span class="job"><span class="spin"></span>{labels[s.kind] ?? s.kind}: {(s.queued + s.running).toLocaleString()} left</span>
    {/if}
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
  .num {
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .ellipsis.name {
    max-width: 150px;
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
