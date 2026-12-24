<script lang="ts">
  import { untrack } from "svelte";
  import Icon from "../../components/Icon.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import { filterSavedAccounts, launchModeLabel } from "../../lib/fleetViews";
  import { plural } from "../../lib/format";
  import { launchStore } from "../../lib/launch.svelte";
  import { monitor } from "../../lib/state.svelte";

  let canLaunch = $derived(
    Boolean(monitor.state?.capabilities?.canLaunchAccounts),
  );
  let hasState = $derived(monitor.state != null);

  // Read once on entry (and whenever state/capabilities first become available).
  let entered = false;
  $effect(() => {
    if (!hasState || !canLaunch) return;
    untrack(() => {
      const force = !entered;
      entered = true;
      launchStore.keepAccounts(force);
    });
  });

  let accounts = $derived(launchStore.savedAccounts);
  let groups = $derived(launchStore.savedGroups);
  let onlineCount = $derived(accounts.filter((a) => a.online).length);
  let shownAccounts = $derived(
    filterSavedAccounts(accounts, launchStore.filter),
  );

  let groupRows = $derived(
    groups.map((group) => {
      const key = `group:${group.name.toLowerCase()}`;
      return {
        group,
        key,
        offline: Math.max(0, group.totalCount - group.onlineCount),
        busy: launchStore.launching.has(key),
        rowNote: launchStore.noteFor(key),
      };
    }),
  );

  let accountRows = $derived(
    shownAccounts.map((account) => {
      const key = `user:${account.username.toLowerCase()}`;
      return {
        account,
        key,
        busy: launchStore.launching.has(key),
        rowNote: launchStore.noteFor(key),
        showUsername: Boolean(
          account.displayName && account.displayName !== account.username,
        ),
        extraTags: [...account.groups, ...account.tags],
      };
    }),
  );

  let setupText = $derived.by(() => {
    const d = launchStore.data;
    if (!d) return "";
    return [
      d.server ? `Server: ${d.server}` : "",
      d.mode ? launchModeLabel(d.mode) : "",
      d.script ? `Script: ${d.script}${d.autoStart ? " (auto-start)" : ""}` : "",
    ]
      .filter(Boolean)
      .join(" · ");
  });
</script>

{#if !monitor.state}
  <div class="sheet waiting" role="status" aria-label="Loading saved accounts">
    {#each [0, 1, 2, 3] as idx (idx)}
      <div class="row"><i></i><i></i><i></i></div>
    {/each}
  </div>
{:else if !canLaunch || (launchStore.data && !launchStore.data.available)}
  <section class="sheet empty">
    <h2>Saved accounts aren't available here</h2>
    <p>
      This host doesn't launch saved accounts (for example, a headless server
      without a keychain). Start accounts on the machine itself, or open Monitor
      &amp; Control from a desktop Turu.
    </p>
  </section>
{:else if !launchStore.data}
  {#if launchStore.failed}
    <section class="sheet empty">
      <h2>Couldn't read saved accounts</h2>
      <p>{launchStore.failed}</p>
      <button
        type="button"
        class="btn"
        data-launch="again"
        onclick={() => launchStore.keepAccounts(true)}
      >
        Try again
      </button>
    </section>
  {:else}
    <div
      class="sheet waiting"
      role="status"
      aria-label="Reading saved accounts"
    >
      {#each [0, 1, 2, 3] as idx (idx)}
        <div class="row"><i></i><i></i><i></i></div>
      {/each}
    </div>
  {/if}
{:else if accounts.length === 0}
  <section class="sheet empty">
    <h2>No saved accounts yet</h2>
    <p>
      Add accounts and groups in Turu: Army › Accounts. Passwords stay in your
      system keychain and are never sent to the browser.
    </p>
  </section>
{:else}
  <h2 class="sr">Launch</h2>

  {#if !monitor.allowControl}
    <p class="aside">
      Control is off. Turn on Allow Control in Turu: Options › Application ›
      Monitor &amp; Control to launch accounts.
    </p>
  {/if}

  {#if setupText}
    <p class="quiet launch-meta">
      {setupText} · Passwords stay in your system keychain.
    </p>
  {/if}

  {#if groupRows.length > 0}
    <section class="sheet panel" data-key="launch-groups">
      <h2>Groups</h2>
      <ul class="fleet-list">
        {#each groupRows as row (row.key)}
          <li data-key={row.key}>
            <div class="launch-main">
              <div>
                <b>{row.group.name}</b>
                <small>
                  {row.group.onlineCount} of{" "}
                  {plural(row.group.totalCount, "account")}
                  {" "}online{#if row.group.accounts.length > 0}
                    {" "}· {#each row.group.accounts as username, idx (username.toLowerCase())}
                      {#if idx > 0}{", "}{/if}<span class="priv">{username}</span>
                    {/each}
                  {/if}
                </small>
              </div>
            </div>
            <div class="acts">
              {#if monitor.allowControl}
                {#if row.offline === 0}
                  <StateBadge kind="ok" text="All online" />
                {:else}
                  <button
                    type="button"
                    class="btn pri"
                    data-launch-group={row.group.name}
                    aria-busy={row.busy || undefined}
                    onclick={() => void launchStore.launchGroup(row.group.name)}
                  >
                    <Icon name="launch" />
                    <span>Launch group ({row.offline})</span>
                  </button>
                {/if}
              {/if}
            </div>
            {#if row.rowNote}
              <p class={`said${row.rowNote.bad ? " bad" : ""}`} role="status">
                {#each row.rowNote.fragments as frag, idx (idx)}
                  {#if frag.priv}
                    <span class="priv">{frag.text}</span>
                  {:else}
                    {frag.text}
                  {/if}
                {/each}
              </p>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <section class="sheet panel" data-key="launch-accounts">
    <div class="title">
      <h2>
        Accounts <small>{onlineCount} of {accounts.length} online</small>
      </h2>
      {#if accounts.length > 6}
        <label class="search compact">
          <Icon name="search" />
          <span class="sr">Filter accounts</span>
          <input
            type="search"
            data-launch-filter
            placeholder="Filter accounts"
            bind:value={launchStore.filter}
            autocomplete="off"
            spellcheck="false"
          />
        </label>
      {/if}
    </div>

    {#if accountRows.length > 0}
      <ul class="fleet-list">
        {#each accountRows as row (row.key)}
          <li data-key={row.key}>
            <div class="launch-main">
              <span class="launch-state">
                <StateBadge
                  kind={row.account.online ? "ok" : "off"}
                  text={row.account.online ? "Online" : "Offline"}
                />
              </span>
              <div>
                <b class="priv">{row.account.label}</b>
                {#if row.showUsername || row.extraTags.length > 0}
                  <small>
                    {#if row.showUsername}
                      <span class="priv">{row.account.username}</span>{#if row.extraTags.length > 0}
                        {" "}· {" "}
                      {/if}
                    {/if}
                    {row.extraTags.join(" · ")}
                  </small>
                {/if}
              </div>
            </div>
            {#if !row.account.online && monitor.allowControl}
              <div class="acts">
                <button
                  type="button"
                  class="btn"
                  data-launch-user={row.account.username}
                  data-launch-label={row.account.label}
                  aria-busy={row.busy || undefined}
                  onclick={() =>
                    void launchStore.launchAccount(
                      row.account.username,
                      row.account.label,
                    )}
                >
                  <Icon name="launch" /><span>Launch</span>
                </button>
              </div>
            {/if}
            {#if row.rowNote}
              <p class={`said${row.rowNote.bad ? " bad" : ""}`} role="status">
                {#each row.rowNote.fragments as frag, idx (idx)}
                  {#if frag.priv}
                    <span class="priv">{frag.text}</span>
                  {:else}
                    {frag.text}
                  {/if}
                {/each}
              </p>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">
        No saved account matches “{launchStore.filter.trim()}”.
      </p>
    {/if}
  </section>
{/if}
