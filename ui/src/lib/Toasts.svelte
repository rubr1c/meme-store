<script lang="ts">
  import { toasts, holdToast } from "./store.svelte";

  function act(id: number, run: () => void) {
    const i = toasts.findIndex((t) => t.id === id);
    if (i >= 0) toasts.splice(i, 1);
    run();
  }
</script>

<div class="toasts">
  {#each toasts as t (t.id)}
    <div class="toast {t.kind}" role="status" onpointerenter={() => holdToast(t.id, true)} onpointerleave={() => holdToast(t.id, false)}>
      <span>{t.text}</span>
      {#if t.action}
        <button class="act" onclick={() => act(t.id, t.action!.run)}>{t.action.label}</button>
      {/if}
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    bottom: 42px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    z-index: 200;
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: center;
    gap: 12px;
    background: var(--bg-2);
    border: 1px solid var(--line-strong);
    border-left-width: 3px;
    padding: 8px 14px 8px 12px;
    border-radius: var(--radius);
    box-shadow: 0 10px 30px rgba(8, 9, 10, 0.6);
    max-width: 620px;
    pointer-events: auto;
    animation: pop 0.15s ease-out;
  }
  .toast.success {
    border-left-color: var(--accent);
  }
  .toast.error {
    border-left-color: var(--err);
  }
  .act {
    pointer-events: auto;
    padding: 2px 10px;
    font-weight: 600;
    color: var(--accent-text);
    background: transparent;
    border-color: var(--accent-line);
  }
  @keyframes pop {
    from {
      transform: translateY(6px);
      opacity: 0;
    }
  }
</style>
