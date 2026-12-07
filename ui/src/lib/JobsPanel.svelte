<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount } from "svelte";
  import { store, toast } from "./store.svelte";
  import { api, type FailedJob } from "./api";

  let failed = $state<FailedJob[]>([]);

  async function load() {
    failed = await api.failedJobs();
    await store.refreshJobs();
  }
  onMount(load);

  async function retry(kind: string | null = null) {
    const n = await api.retryFailedJobs(kind);
    toast(`Retrying ${n} job${n === 1 ? "" : "s"}`, "success");
    await load();
  }

  async function clear() {
    await api.clearFailedJobs(null);
    await load();
  }

  const labels: Record<string, string> = { thumb: "Thumbnails", ocr: "Text reading (OCR)", download: "Discord downloads", download_big: "Big Discord downloads (over 25 MB)", refetch: "Re-downloading missing files", upload: "Discord uploads", fetch: "Link downloads" };
  const linkOf = (f: FailedJob) => (f.kind === "fetch" ? ((f.payload as { url?: string } | null)?.url ?? "") : "");
</script>

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (store.showJobs = false)}>
  <div class="panel">
    <div class="head">
      <h3>Background jobs</h3>
      <button class="ghost icon" onclick={() => (store.showJobs = false)}><Icon name="x" /></button>
    </div>
    <p class="muted">
      Every task is saved, so closing the app never loses work. Failed tasks are retried automatically with growing
      delays; the ones below gave up.
    </p>

    <table>
      <thead><tr><th>Task</th><th>Waiting</th><th>Running</th><th>Failed</th><th></th></tr></thead>
      <tbody>
        {#each store.jobStats as s (s.kind)}
          <tr>
            <td>{labels[s.kind] ?? s.kind}</td>
            <td>{s.queued}</td>
            <td>{s.running}</td>
            <td class:bad={s.failed > 0}>{s.failed}</td>
            <td>{#if s.failed}<button class="small" onclick={() => retry(s.kind)}><Icon name="refresh" size={12} />Retry</button>{/if}</td>
          </tr>
        {:else}
          <tr><td colspan="5" class="faint">Nothing running.</td></tr>
        {/each}
      </tbody>
    </table>

    {#if failed.length}
      <div class="head2">
        <span>Failed ({failed.length})</span>
        <div>
          <button class="small" onclick={() => retry(null)}><Icon name="refresh" size={12} />Retry all</button>
          <button class="small" onclick={clear}>Dismiss all</button>
        </div>
      </div>
      <div class="list">
        {#each failed as f (f.id)}
          <div class="fail">
            <div>
              <b>{labels[f.kind] ?? f.kind}</b>{#if f.item_id} · meme #{f.item_id}{/if}{#if linkOf(f)} · <span class="selectable">{linkOf(f)}</span>{/if} · {f.attempts} tries
            </div>
            <div class="err selectable">{f.last_error ?? "unknown error"}</div>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(8, 9, 10, 0.62);
    display: grid;
    place-items: center;
    z-index: 120;
  }
  .panel {
    width: 620px;
    max-height: 80vh;
    overflow: auto;
    background: var(--bg-1);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 18px;
  }
  .head,
  .head2 {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .head2 {
    margin: 16px 0 8px;
    font-weight: 600;
  }
  h3 {
    margin: 0;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    margin-top: 10px;
  }
  th,
  td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--line);
  }
  th {
    color: var(--text-3);
    font-weight: 600;
    font-size: 12px;
  }
  .bad {
    color: var(--err);
  }
  .small {
    padding: 3px 8px;
    font-size: 12px;
  }
  .fail {
    padding: 8px 0;
    border-bottom: 1px solid var(--line);
    font-size: 12px;
  }
  .err {
    color: var(--err);
    margin-top: 2px;
    word-break: break-word;
  }
</style>
