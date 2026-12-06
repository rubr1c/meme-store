<script lang="ts">
  import { dialog } from "./store.svelte";

  let input: HTMLInputElement | undefined = $state();

  $effect(() => {
    if (dialog.current?.kind === "prompt" && input) {
      input.focus();
      input.select();
    }
  });

  function close(ok: boolean) {
    const d = dialog.current;
    if (!d) return;
    dialog.current = null;
    if (!ok) return d.resolve(null);
    if (d.kind === "prompt") {
      const v = d.value.trim();
      d.resolve(v ? v : null);
    } else d.resolve("ok");
  }
</script>

{#if dialog.current}
  {@const d = dialog.current}
  <div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && close(false)}>
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <form
      class="dialog"
      onsubmit={(e) => {
        e.preventDefault();
        close(true);
      }}
      onkeydown={(e) => e.key === "Escape" && close(false)}
    >
      <h3>{d.title}</h3>
      {#if d.message}<p class="muted">{d.message}</p>{/if}
      {#if d.kind === "prompt"}
        <input type="text" bind:this={input} bind:value={d.value} placeholder={d.placeholder} />
      {/if}
      <div class="buttons">
        <button type="button" onclick={() => close(false)}>Cancel</button>
        <!-- svelte-ignore a11y_autofocus -->
        <button type="submit" class={d.danger ? "danger" : "primary"} autofocus={d.kind === "confirm"}>{d.confirmLabel}</button>
      </div>
    </form>
  </div>
{/if}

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
    width: 420px;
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
  input {
    width: 100%;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 16px;
  }
</style>
