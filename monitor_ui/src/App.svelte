<script lang="ts">
  import { FEATURES } from "./lib/contracts";

  let ready = $state(true);
</script>

<main class="shell" data-section="fleet" data-ready={ready}>
  <header class="top">
    <img class="logo" src="/assets/icon.svg" alt="" width="28" height="28" />
    <h1>Turu Monitor &amp; Control</h1>
  </header>
  <section class="panel">
    <p>
      Svelte 5 toolchain scaffold ready ({FEATURES.length} hub features registered).
    </p>
  </section>
</main>

<style>
  .shell {
    min-height: 100dvh;
    display: grid;
    grid-template-rows: 56px minmax(0, 1fr);
  }

  .top {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 16px;
    background: var(--paper);
    border-bottom: 1px solid var(--line);
  }

  .top h1 {
    font-size: 16px;
    color: var(--ink);
  }

  .panel {
    padding: 20px 16px;
    color: var(--ink2);
  }
</style>
