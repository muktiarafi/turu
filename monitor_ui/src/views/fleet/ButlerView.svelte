<script lang="ts">
  import { untrack } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import Icon from "../../components/Icon.svelte";
  import MapName from "../../components/MapName.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import Who from "../../components/Who.svelte";
  import { botPath, getJson, postBot } from "../../lib/api";
  import { butlerCandidates, tidyButlerReply } from "../../lib/fleetViews";
  import { plural } from "../../lib/format";
  import { nameOf, type TextFragment } from "../../lib/model";
  import { monitor } from "../../lib/state.svelte";
  import type { ButlerReply } from "../../lib/types";

  const POLL_MS = 3000;

  interface ButlerSaid {
    readonly fragments: readonly TextFragment[];
    readonly bad: boolean;
    readonly until: number;
  }

  let selectedMasterId = $state<string | null>(null);
  let data = $state<ButlerReply | null>(null);
  let dataFor = $state<string | null>(null);
  let failed = $state<string>("");
  let sendingByMaster = new SvelteMap<string, string>();
  let followTarget = $state<string>("");
  let said = $state<ButlerSaid | null>(null);

  let reqSeq = 0;
  let readingFor: string | null = null;
  let readingSeq = 0;
  let activeController: AbortController | null = null;
  let alive = true;

  let candidates = $derived(
    butlerCandidates(monitor.bots, monitor.hostCapabilities),
  );
  let master = $derived(
    (selectedMasterId
      ? candidates.find((b) => b.id === selectedMasterId)
      : null) ??
      candidates[0] ??
      null,
  );
  let masterId = $derived(master?.id ?? null);
  let sending = $derived(
    masterId != null ? (sendingByMaster.get(masterId) ?? "") : "",
  );
  let anyOnline = $derived(monitor.bots.some((b) => b.online));
  let activeSaid = $derived(
    said && monitor.nowPerf <= said.until ? said : null,
  );
  let masterWhy = $derived(master ? monitor.readOnlyOf(master) : null);
  let allow = $derived(Boolean(!masterWhy && data?.enabled));
  let accounts = $derived(data?.accounts ?? []);
  let accountRows = $derived(
    accounts.map((account) => ({
      account,
      key: account.username.toLowerCase(),
    })),
  );
  let summonable = $derived(
    accounts.filter((a) => !a.summoned && !a.unavailable).length,
  );
  let followers = $derived(data?.followers ?? []);

  function say(fragments: string | readonly TextFragment[], bad = false): void {
    const list: readonly TextFragment[] =
      typeof fragments === "string" ? [{ text: fragments }] : fragments;
    said = {
      fragments: list,
      bad,
      until: performance.now() + (bad ? 15_000 : 6_000),
    };
  }

  function isReading(id: string): boolean {
    return readingFor === id && readingSeq === reqSeq;
  }

  function readButler(id: string, force = false): void {
    if (!force && isReading(id)) return;
    if (force) activeController?.abort();
    const mine = ++reqSeq;
    readingFor = id;
    readingSeq = mine;
    if (force) failed = "";
    const controller = (activeController = new AbortController());
    getJson<unknown>(botPath(id, "/butler"), controller.signal)
      .then(
        (reply) => {
          if (!alive || mine !== reqSeq || masterId !== id || controller.signal.aborted) {
            return;
          }
          data = tidyButlerReply(reply);
          dataFor = id;
          failed = "";
        },
        (err) => {
          if (!alive || mine !== reqSeq || masterId !== id || controller.signal.aborted) {
            return;
          }
          if (!data || dataFor !== id) {
            failed = err instanceof Error ? err.message : String(err);
          }
        },
      )
      .finally(() => {
        if (readingSeq === mine) {
          readingFor = null;
          readingSeq = 0;
        }
        if (activeController === controller) activeController = null;
      });
  }

  // Re-fetch when switching master (or mounting), poll every 3 s while open, abort on cleanup.
  $effect(() => {
    const id = masterId;
    alive = true;
    untrack(() => {
      reqSeq += 1;
      activeController?.abort();
      activeController = null;
      readingFor = null;
      readingSeq = 0;
      if (id == null) {
        data = null;
        dataFor = null;
        failed = "";
        said = null;
        return;
      }
      if (dataFor !== id) {
        data = null;
        dataFor = null;
        failed = "";
        said = null;
      }
      readButler(id, true);
    });

    if (id == null) {
      return () => {
        alive = false;
      };
    }

    const timer = setInterval(() => {
      if (
        alive &&
        masterId === id &&
        !sendingByMaster.has(id) &&
        !isReading(id) &&
        !(failed && (!data || dataFor !== id))
      ) {
        readButler(id, false);
      }
    }, POLL_MS);

    return () => {
      alive = false;
      clearInterval(timer);
      reqSeq += 1;
      readingFor = null;
      readingSeq = 0;
      activeController?.abort();
      activeController = null;
    };
  });

  function handleMasterChange(event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    selectedMasterId = select.value || null;
  }

  async function butlerAction(
    key: string,
    route: string,
    label?: string | readonly TextFragment[],
  ): Promise<boolean> {
    const m = master;
    if (!m) return false;
    const id = m.id;
    if (sendingByMaster.has(id)) return false;
    const kind = key.split(":")[0];
    reqSeq += 1;
    activeController?.abort();
    sendingByMaster.set(id, key);
    said = null;
    try {
      const reply = await postBot(id, route);
      if (!alive) return true;
      reqSeq += 1;
      if (masterId === id) {
        data = tidyButlerReply(reply);
        dataFor = id;
        failed = "";
        if (label) say(label);
        else if (kind === "summon-all") say("Summoned available accounts.");
        else if (kind === "release-all") say("Released all followers.");
        else if (kind === "unfollow") say("Stopped following.");
      }
      monitor.note(`Butler ${kind}: done`, nameOf(m));
      return true;
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`Butler ${kind}: failed`, nameOf(m), "err");
      if (alive && masterId === id) say(message, true);
      return false;
    } finally {
      if (sendingByMaster.get(id) === key) {
        sendingByMaster.delete(id);
      }
    }
  }

  async function handleFollowSubmit(event: SubmitEvent) {
    event.preventDefault();
    const target = followTarget.trim();
    const actingId = masterId;
    if (!target || !actingId) return;
    const ok = await butlerAction(
      "follow-form",
      `/butler/follow?master=${encodeURIComponent(target)}`,
      [{ text: "Following " }, { text: target, priv: true }, { text: "." }],
    );
    if (ok && masterId === actingId && followTarget.trim() === target) {
      followTarget = "";
    }
  }
</script>

{#if !monitor.state}
  <div class="sheet waiting" role="status" aria-label="Loading Butler">
    {#each [0, 1, 2, 3] as idx (idx)}
      <div class="row"><i></i><i></i><i></i></div>
    {/each}
  </div>
{:else if !master}
  <section class="sheet empty">
    <h2>
      {anyOnline ? "No online bot supports Butler" : "No bots are online"}
    </h2>
    <p>
      {anyOnline
        ? "Update Turu on those machines to summon or follow accounts from here."
        : "Open a game tab in Turu or launch an account first, then summon or follow accounts here."}
    </p>
  </section>
{:else if !data || dataFor !== master.id}
  {#if failed}
    <section class="sheet empty">
      <h2>Couldn't read Butler</h2>
      <p>{failed}</p>
      <button
        type="button"
        class="btn"
        data-butler="again"
        onclick={() => readButler(master.id, true)}
      >
        Try again
      </button>
    </section>
  {:else}
    <div class="sheet waiting" role="status" aria-label="Reading Butler">
      {#each [0, 1, 2, 3] as idx (idx)}
        <div class="row"><i></i><i></i><i></i></div>
      {/each}
    </div>
  {/if}
{:else}
  <h2 class="sr">Butler</h2>

  {#if masterWhy}
    <p class="aside">{masterWhy}</p>
  {/if}

  {#if !data.enabled}
    <p class="aside warn">
      Butler is turned off. Enable ButlerV5 in Turu: Plugins › Butler.
    </p>
  {/if}

  <section class="sheet panel" data-key="butler-head">
    <div class="title">
      <h2>Butler</h2>
      {#if candidates.length > 1}
        <label class="inline-select">
          <span>Acting as</span>
          <select
            class="priv"
            data-butler-master
            value={master.id}
            onchange={handleMasterChange}
          >
            {#each candidates as candidate (candidate.id)}
              <option value={candidate.id}>{nameOf(candidate)}</option>
            {/each}
          </select>
        </label>
      {:else}
        <span class="butler-who">
          Acting as <Who name={data.username || nameOf(master)} />
        </span>
      {/if}
    </div>

    <p class="quiet">
      {#if data.server}On {data.server}{" · "}{/if}{#if followers.length > 0}
        Summoning {plural(followers.length, "follower")}:{" "}
        {#each followers as follower, idx (follower.toLowerCase())}
          {#if idx > 0}{", "}{/if}<Who name={follower} />
        {/each}
      {:else}
        Not summoning anyone.
      {/if}
    </p>

    {#if data.following}
      <div class="butler-banner">
        <p>
          <StateBadge kind="warn" text="Following" />
          <Who name={data.following.master} />{#if data.following.summoned}{" (summoned)"}{/if}{#if data.following.parked}{" · parked"}{/if}
        </p>
        {#if allow}
          <button
            type="button"
            class="btn dan"
            data-butler-cmd="unfollow"
            aria-busy={sending === "unfollow" || undefined}
            onclick={() =>
              void butlerAction(
                "unfollow",
                "/butler/unfollow",
                "Stopped following.",
              )}
          >
            <Icon name="x" /><span>Stop following</span>
          </button>
        {/if}
      </div>
    {/if}

    {#if allow && !data.following}
      <div class="acts">
        <button
          type="button"
          class="btn pri"
          data-butler-cmd="summon-all"
          disabled={!summonable || Boolean(sending)}
          aria-busy={sending === "summon-all" || undefined}
          onclick={() =>
            void butlerAction(
              "summon-all",
              "/butler/summon-all",
              "Summoned available accounts.",
            )}
        >
          <Icon name="butler" />
          <span>Summon all{summonable ? ` (${summonable})` : ""}</span>
        </button>
        <button
          type="button"
          class="btn dan"
          data-butler-cmd="release-all"
          disabled={!followers.length || Boolean(sending)}
          aria-busy={sending === "release-all" || undefined}
          onclick={() =>
            void butlerAction(
              "release-all",
              "/butler/release-all",
              "Released all followers.",
            )}
        >
          <Icon name="x" />
          <span>Release all{followers.length ? ` (${followers.length})` : ""}</span>
        </button>
      </div>

      <form
        id="butlerFollow"
        class="fields butler-follow"
        onsubmit={(e) => void handleFollowSubmit(e)}
      >
        <label>
          Follow another account
          <input
            type="text"
            data-butler-target
            class="priv"
            placeholder="Master username"
            bind:value={followTarget}
            maxlength="64"
            autocomplete="off"
            autocapitalize="none"
            spellcheck="false"
          />
        </label>
        <button
          type="submit"
          class="btn"
          aria-busy={sending === "follow-form" || undefined}
        >
          <Icon name="person" /><span>Follow</span>
        </button>
      </form>
    {/if}

    {#if activeSaid}
      <p class={`said${activeSaid.bad ? " bad" : ""}`} role="status">
        {#each activeSaid.fragments as frag, idx (idx)}
          {#if frag.priv}
            <b class="priv">{frag.text}</b>
          {:else}
            {frag.text}
          {/if}
        {/each}
      </p>
    {/if}
  </section>

  <section class="sheet panel" data-key="butler-roster">
    <h2>
      Online accounts <small>{plural(accounts.length, "other account")}</small>
    </h2>
    {#if accountRows.length > 0}
      <ul class="fleet-list">
        {#each accountRows as row (row.key)}
          <li data-key={row.key}>
            <div class="butler-main">
              <div>
                <b class="priv">{row.account.username}</b>{#if row.account.class}
                  {" "}<small>{row.account.class}</small>
                {/if}
                {#if row.account.server || row.account.map || row.account.cell}
                  <small>
                    {#if row.account.server}{row.account.server}{#if row.account.map || row.account.cell}{" · "}{/if}{/if}{#if row.account.map}<MapName map={row.account.map} />{#if row.account.cell}{" · "}{/if}{/if}{#if row.account.cell}{row.account.cell}{/if}
                  </small>
                {/if}
              </div>
              <div class="butler-state">
                {#if row.account.summoned}
                  <StateBadge kind="ok" text="Summoned" />
                {:else if row.account.following}
                  <span class="state warn">
                    <i class="dot"></i>
                    <span>
                      Following <span class="priv">{row.account.following}</span>
                    </span>
                  </span>
                {:else if row.account.parking}
                  <StateBadge kind="warn" text="Parking" />
                {:else if row.account.script}
                  <StateBadge kind="ok" text={row.account.script} />
                {:else}
                  <StateBadge kind="ok" text="Online" />
                {/if}
              </div>
            </div>

            <div class="acts">
              {#if !allow}
                {#if row.account.unavailable}
                  <span class="quiet">{row.account.unavailable}</span>
                {/if}
              {:else if row.account.summoned}
                <button
                  type="button"
                  class="btn dan"
                  data-butler-cmd={`rel:${row.key}`}
                  aria-busy={sending === `rel:${row.key}` || undefined}
                  onclick={() =>
                    void butlerAction(
                      `rel:${row.key}`,
                      `/butler/release?user=${encodeURIComponent(row.account.username)}`,
                      [
                        { text: "Released " },
                        { text: row.account.username, priv: true },
                        { text: "." },
                      ],
                    )}
                >
                  <span>Release</span>
                </button>
              {:else if row.account.unavailable}
                <span class="quiet butler-why">{row.account.unavailable}</span>
              {:else}
                <button
                  type="button"
                  class="btn"
                  data-butler-cmd={`sum:${row.key}`}
                  aria-busy={sending === `sum:${row.key}` || undefined}
                  onclick={() =>
                    void butlerAction(
                      `sum:${row.key}`,
                      `/butler/summon?user=${encodeURIComponent(row.account.username)}`,
                      [
                        { text: "Summoned " },
                        { text: row.account.username, priv: true },
                        { text: "." },
                      ],
                    )}
                >
                  <span>Summon</span>
                </button>
              {/if}

              {#if allow && !data.following && !row.account.summoned}
                <button
                  type="button"
                  class="btn quietly"
                  data-butler-cmd={`fol:${row.key}`}
                  aria-busy={sending === `fol:${row.key}` || undefined}
                  onclick={() =>
                    void butlerAction(
                      `fol:${row.key}`,
                      `/butler/follow?master=${encodeURIComponent(row.account.username)}`,
                      [
                        { text: "Following " },
                        { text: row.account.username, priv: true },
                        { text: "." },
                      ],
                    )}
                >
                  <span>Follow</span>
                </button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">
        No other accounts are publishing Butler state on this machine right now.
      </p>
    {/if}
  </section>
{/if}
