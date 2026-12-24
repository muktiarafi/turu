<script lang="ts">
  import { nameOf } from "../lib/model";
  import {
    DROPS,
    KINDS,
    prefOf,
    type DropsPreference,
    type NotificationKind,
  } from "../lib/news";
  import { notify } from "../lib/notify.svelte";
  import { monitor } from "../lib/state.svelte";
  import Icon from "./Icon.svelte";

  const BOT_MODE_OPTIONS: readonly (readonly ["same" | "own" | "none", string])[] = [
    ["same", "Use default"],
    ["own", "Custom"],
    ["none", "Muted"],
  ];

  const BOT_KINDS = KINDS.filter(([kind]) => kind !== "machine");

  const GLOBAL_KIND_ROWS = KINDS.map(([kind, label, about]) => ({
    kind,
    label,
    about,
    id: `tell-${kind}`,
  }));

  let dialogEl: HTMLDialogElement | undefined = $state();

  $effect(() => {
    if (!dialogEl) return;
    if (notify.dialogOpen && !dialogEl.open) {
      dialogEl.showModal();
    } else if (!notify.dialogOpen && dialogEl.open) {
      dialogEl.close();
    }
  });

  // Character names with saved prefs or currently logged in, deduplicated case-insensitively.
  let botRows = $derived.by(() => {
    const names = new Map<string, string>();
    for (const p of Object.values(notify.prefs.bots)) {
      names.set(p.name.toLowerCase(), p.name);
    }
    for (const b of monitor.bots) {
      if (b.snapshot?.name) {
        const name = nameOf(b);
        names.set(name.toLowerCase(), name);
      }
    }
    return [...names.values()]
      .sort((a, b) => a.localeCompare(b))
      .map((name) => {
        const pref = prefOf(notify.prefs, name);
        const mode: "same" | "own" | "none" = pref?.muted
          ? "none"
          : pref?.own
            ? "own"
            : "same";
        const encoded = encodeURIComponent(name);
        return {
          key: name.toLowerCase(),
          name,
          mode,
          ownPrefs: pref?.own ?? null,
          rowId: `who-${encoded}`,
          subKinds: BOT_KINDS.map(([kind, label]) => ({
            kind,
            label,
            subId: `tell-${kind}-${encoded}`,
          })),
        };
      });
  });

  function handleClose() {
    notify.closePanel();
  }

  async function handleToggleMain(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    if (notify.asking) {
      input.checked = notify.telling || notify.asking;
      return;
    }
    await notify.toggleEnabled(input.checked);
    input.checked = notify.telling || notify.asking;
  }

  function handleKindToggle(
    kind: NotificationKind,
    event: Event,
    who?: string,
  ) {
    if (kind === "drops") return;
    const input = event.currentTarget as HTMLInputElement;
    notify.setTellBoolean(kind, input.checked, who);
  }

  function handleDropsSelect(event: Event, who?: string) {
    const select = event.currentTarget as HTMLSelectElement;
    notify.setTellDrops(select.value as DropsPreference, who);
  }

  function handleBotModeChange(name: string, event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    notify.setBotMode(name, select.value as "same" | "own" | "none");
  }
</script>

<dialog
  bind:this={dialogEl}
  id="notifyDialog"
  class="notify"
  data-section="fleet"
  aria-labelledby="notifyTitle"
  onclose={handleClose}
>
  <header>
    <h2 id="notifyTitle">Notifications</h2>
    <button
      type="button"
      class="btn sq"
      data-do="notify-close"
      aria-label="Close"
      onclick={() => notify.closePanel()}
    >
      <Icon name="x" />
    </button>
  </header>

  <p>
    Notifications only arrive while this page stays open (in a tab or installed
    app). If you close the page or lock your phone for a while, alerts won't
    come through. Use Turu's Discord webhook for background alerts.
  </p>

  <div id="notifyBody">
    {#if !notify.supportInfo.can}
      <p class="aside">
        {notify.supportInfo.why}{#if notify.supportInfo.command}{" "}<code>{notify.supportInfo.command}</code>.{/if}
      </p>
    {:else}
      <div class="opt" data-key="notifyOn">
        <label for="notifyOn">Enable on this device</label>
        <input
          type="checkbox"
          class="switch"
          id="notifyOn"
          data-notify="on"
          checked={notify.telling || notify.asking}
          aria-busy={notify.asking || undefined}
          onchange={(e) => void handleToggleMain(e)}
        />
      </div>

      {#if !notify.telling}
        <p class="said" role="status">
          {notify.asking
            ? "Waiting for browser notification permission…"
            : notify.said}
        </p>
      {:else}
        <div class="acts">
          <button
            type="button"
            class="btn"
            data-do="notify-test"
            onclick={() => void notify.sendTest()}
          >
            <Icon name="bell" /><span>Send test</span>
          </button>
          <p class="said" role="status">{notify.said}</p>
        </div>

        <h3>Notify me when</h3>
        {#each GLOBAL_KIND_ROWS as row (row.kind)}
          {#if row.kind === "drops"}
            <div class="opt" data-key={row.id}>
              <label for={row.id}>{row.label}</label>
              <select
                id={row.id}
                data-notify={row.kind}
                value={notify.prefs.tell.drops}
                onchange={(e) => handleDropsSelect(e)}
              >
                {#each DROPS as [val, text] (val)}
                  <option value={val}>{text}</option>
                {/each}
              </select>
            </div>
          {:else}
            <div class="opt" data-key={row.id}>
              <label for={row.id}>
                {row.label}{#if row.about}<small>{row.about}</small>{/if}
              </label>
              <input
                type="checkbox"
                class="switch"
                id={row.id}
                data-notify={row.kind}
                checked={notify.prefs.tell[row.kind]}
                onchange={(e) => handleKindToggle(row.kind, e)}
              />
            </div>
          {/if}
        {/each}

        {#if notify.usesWatchList}
          <label class="watch" data-key="items">
            Items to watch for
            <input
              type="text"
              data-notify="items"
              class="text"
              value={notify.prefs.items}
              placeholder="Void Aura, Nulgath Larvae"
              autocomplete="off"
              autocapitalize="none"
              spellcheck="false"
              oninput={(e) =>
                notify.setItems((e.currentTarget as HTMLInputElement).value)}
            />
            <small>Comma-separated keywords (partial item names work).</small>
          </label>
        {/if}

        <h3>Bots</h3>
        {#if botRows.length === 0}
          <p class="quiet">Bots appear here once they log into the game.</p>
        {:else}
          {#each botRows as botRow (botRow.key)}
            <div class="opt" data-key={botRow.rowId}>
              <label for={botRow.rowId} class="priv">{botRow.name}</label>
              <select
                id={botRow.rowId}
                data-notify="bot"
                data-who={botRow.name}
                value={botRow.mode}
                onchange={(e) => handleBotModeChange(botRow.name, e)}
              >
                {#each BOT_MODE_OPTIONS as [val, text] (val)}
                  <option value={val}>{text}</option>
                {/each}
              </select>
            </div>
            {#if botRow.mode === "own" && botRow.ownPrefs}
              <div
                class="own"
                data-key={`own ${botRow.name}`}
                role="group"
                aria-label="What to tell for this bot"
              >
                {#each botRow.subKinds as sub (sub.kind)}
                  {#if sub.kind === "drops"}
                    <div class="opt" data-key={sub.subId}>
                      <label for={sub.subId}>{sub.label}</label>
                      <select
                        id={sub.subId}
                        data-notify={sub.kind}
                        data-who={botRow.name}
                        value={botRow.ownPrefs.drops}
                        onchange={(e) => handleDropsSelect(e, botRow.name)}
                      >
                        {#each DROPS as [val, text] (val)}
                          <option value={val}>{text}</option>
                        {/each}
                      </select>
                    </div>
                  {:else}
                    <div class="opt" data-key={sub.subId}>
                      <label for={sub.subId}>{sub.label}</label>
                      <input
                        type="checkbox"
                        class="switch"
                        id={sub.subId}
                        data-notify={sub.kind}
                        data-who={botRow.name}
                        checked={botRow.ownPrefs[sub.kind]}
                        onchange={(e) =>
                          handleKindToggle(sub.kind, e, botRow.name)}
                      />
                    </div>
                  {/if}
                {/each}
              </div>
            {/if}
          {/each}
        {/if}
      {/if}
    {/if}
  </div>
</dialog>
