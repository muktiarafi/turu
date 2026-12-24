<script lang="ts">
  import { untrack } from "svelte";
  import Bar from "../../components/Bar.svelte";
  import Icon from "../../components/Icon.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import { getJson, postHost } from "../../lib/api";
  import {
    fileNameOf,
    queueMemberTone,
    queueStepTone,
    tidyArmyQueue,
  } from "../../lib/fleetViews";
  import { picker } from "../../lib/picker.svelte";
  import { monitor } from "../../lib/state.svelte";
  import type { ArmyQueueReply, StateTone } from "../../lib/types";

  const POLL_MS = 2000;

  interface QueueSaid {
    readonly text: string;
    readonly bad: boolean;
    readonly until: number;
  }

  let data = $state<ArmyQueueReply | null>(null);
  let failed = $state<string>("");
  let sending = $state<string>("");
  let said = $state<QueueSaid | null>(null);

  let reqSeq = 0;
  let readingSeq = 0;
  let activeController: AbortController | null = null;
  let alive = true;

  let hasState = $derived(monitor.state != null);
  let hasArmyQueue = $derived(
    Boolean(monitor.state?.capabilities?.hasArmyQueue),
  );
  let isRunning = $derived(Boolean(data?.status.running));
  let isPaused = $derived(Boolean(data?.status.paused));
  let activeSaid = $derived(
    said && monitor.nowPerf <= said.until ? said : null,
  );

  function say(text: string, bad = false): void {
    said = {
      text,
      bad,
      until: performance.now() + (bad ? 15_000 : 6_000),
    };
  }

  function isReading(): boolean {
    return readingSeq !== 0 && readingSeq === reqSeq;
  }

  function readQueue(force = false): void {
    if (!monitor.state || !monitor.hostCapabilities?.hasArmyQueue) return;
    if (!force && isReading()) return;
    if (force) activeController?.abort();
    const mine = ++reqSeq;
    readingSeq = mine;
    if (force) failed = "";
    const controller = (activeController = new AbortController());
    getJson<unknown>("/api/host/army-queue", controller.signal)
      .then(
        (reply) => {
          if (!alive || mine !== reqSeq || controller.signal.aborted) return;
          data = tidyArmyQueue(reply);
          failed = "";
        },
        (err) => {
          if (!alive || mine !== reqSeq || controller.signal.aborted) return;
          if (!data) {
            failed = err instanceof Error ? err.message : String(err);
          }
        },
      )
      .finally(() => {
        if (readingSeq === mine) readingSeq = 0;
        if (activeController === controller) activeController = null;
      });
  }

  // Initial load on mount / capability readiness; abort on unmount.
  $effect(() => {
    if (!hasState || !hasArmyQueue) return;
    alive = true;
    untrack(() => readQueue(true));
    return () => {
      alive = false;
      reqSeq += 1;
      readingSeq = 0;
      activeController?.abort();
      activeController = null;
    };
  });

  // Poll every 2 s strictly while the queue is running (zero idle polling).
  $effect(() => {
    if (!hasState || !hasArmyQueue || !isRunning) return;
    const timer = setInterval(() => {
      if (alive && !sending && !isReading() && !(failed && !data)) {
        readQueue(false);
      }
    }, POLL_MS);
    return () => clearInterval(timer);
  });

  async function queueAction(
    action: string,
    payload?: Record<string, unknown>,
  ): Promise<void> {
    if (sending) return;
    if (action === "stop") {
      const ok = await monitor.ask(
        "Stop Army Queue?",
        "The queue won't start any more squads. Clients already running stay open.",
        "Stop queue",
        true,
      );
      if (!ok) return;
    }
    reqSeq += 1;
    activeController?.abort();
    sending = action;
    said = null;
    try {
      const reply = await postHost(`/api/host/army-queue/${action}`, payload);
      if (!alive) return;
      reqSeq += 1;
      data = tidyArmyQueue(reply);
      failed = "";
      monitor.note(`Army Queue ${action}: done`, "", "cmd");
      if (action === "preset" && typeof payload?.name === "string") {
        say(`Loaded preset ${payload.name}.`);
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`Army Queue ${action}: ${message}`, "", "err");
      if (alive) say(message, true);
    } finally {
      sending = "";
    }
  }

  function chooseStepScript(stepIndex: number, memberIndex: number | null = null) {
    const step = data?.config.steps[stepIndex];
    if (!step) return;
    const member =
      memberIndex != null ? step.accounts[memberIndex] ?? null : null;
    picker.openCustom({
      section: "fleet",
      forFragments: member
        ? [
            { text: "for " },
            { text: member.label, priv: true },
            { text: ` in ${step.name} (Army Queue)` },
          ]
        : [{ text: `for ${step.name} (Army Queue)` }],
      actionLabel: "Use this script",
      botId: null,
      onPick: async (script) => {
        reqSeq += 1;
        activeController?.abort();
        const reply = await postHost("/api/host/army-queue/step-script", {
          step: stepIndex,
          member: memberIndex,
          path: script.path,
          download: true,
        });
        if (!alive) return;
        reqSeq += 1;
        data = tidyArmyQueue(reply);
        failed = "";
        monitor.note(`Army Queue script: ${script.path}`);
        say(`Set script to ${script.name || fileNameOf(script.path)}.`);
      },
    });
  }

  function clearStepScript(stepIndex: number, memberIndex: number | null = null) {
    void queueAction("step-script", {
      step: stepIndex,
      member: memberIndex,
      path: "",
    });
  }

  function currentPresetValue(): string {
    return data && data.presets.includes(data.config.name)
      ? data.config.name
      : "";
  }

  async function handlePresetChange(event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    const chosen = select.value;
    if (!chosen) {
      select.value = currentPresetValue();
      return;
    }
    await queueAction("preset", { name: chosen });
    select.value = currentPresetValue();
  }

  let allow = $derived(monitor.allowControl);
  let editable = $derived(allow && !isRunning);
  let hasAccounts = $derived(
    (data?.config.steps ?? []).some((s) => s.accounts.length > 0),
  );
  let stateKind = $derived<StateTone>(
    isRunning ? (isPaused ? "warn" : "ok") : "off",
  );
  let stateWord = $derived(
    isRunning
      ? isPaused
        ? "Paused"
        : `Running squad ${data?.status.activeStep ?? 0} of ${data?.config.steps.length ?? 0}`
      : "Idle",
  );
  let stepRows = $derived(
    (data?.config.steps ?? []).map((step, stepIdx) => ({
      step,
      stepIdx,
      stepScript: step.scriptPath
        ? fileNameOf(step.scriptPath)
        : "No squad script",
      isActive: isRunning && data?.status.activeStep === stepIdx + 1,
      members: step.accounts.map((member, memIdx) => ({
        member,
        memIdx,
        custom: Boolean(member.scriptPath),
      })),
    })),
  );
</script>

{#if !monitor.state}
  <div class="sheet waiting" role="status" aria-label="Loading Army Queue">
    {#each [0, 1, 2, 3] as idx (idx)}
      <div class="row"><i></i><i></i><i></i></div>
    {/each}
  </div>
{:else if !hasArmyQueue || (data && !data.available)}
  <section class="sheet empty">
    <h2>Army Queue isn't available here</h2>
    <p>
      This host doesn't run Army Queue. Open Monitor &amp; Control from a
      desktop Turu to run squads in order.
    </p>
  </section>
{:else if !data}
  {#if failed}
    <section class="sheet empty">
      <h2>Couldn't read Army Queue</h2>
      <p>{failed}</p>
      <button
        type="button"
        class="btn"
        data-queue="again"
        onclick={() => readQueue(true)}
      >
        Try again
      </button>
    </section>
  {:else}
    <div class="sheet waiting" role="status" aria-label="Reading Army Queue">
      {#each [0, 1, 2, 3] as idx (idx)}
        <div class="row"><i></i><i></i><i></i></div>
      {/each}
    </div>
  {/if}
{:else}
  <h2 class="sr">Army Queue</h2>

  {#if !allow}
    <p class="aside">
      Control is off. Turn on Allow Control in Turu: Options › Application ›
      Monitor &amp; Control to start or edit the queue.
    </p>
  {/if}

  <section class="sheet panel" data-key="queue-head">
    <div class="title">
      <h2>{data.config.name || "Army Queue"}</h2>
      <StateBadge kind={stateKind} text={stateWord} />
    </div>
    <p class="quiet">{data.status.text || "Ready to start queue."}</p>
    {#if isRunning}
      <div class="queue-bar">
        <Bar
          share={data.status.progress / 100}
          kind={isPaused ? "warn" : "act"}
        />
      </div>
    {/if}
    <div class="acts queue-acts">
      {#if allow}
        {#if isRunning}
          {#if data.status.canPause}
            <button
              type="button"
              class="btn"
              data-queue="pause"
              aria-busy={sending === "pause" || undefined}
              onclick={() => void queueAction("pause")}
            >
              <Icon name="pause" /><span>Pause</span>
            </button>
          {/if}
          {#if data.status.canResume}
            <button
              type="button"
              class="btn pri"
              data-queue="resume"
              aria-busy={sending === "resume" || undefined}
              onclick={() => void queueAction("resume")}
            >
              <Icon name="play" /><span>Resume</span>
            </button>
          {/if}
          <button
            type="button"
            class="btn dan"
            data-queue="stop"
            aria-busy={sending === "stop" || undefined}
            onclick={() => void queueAction("stop")}
          >
            <Icon name="stop" /><span>Stop queue</span>
          </button>
        {:else}
          <button
            type="button"
            class="btn pri"
            data-queue="start"
            disabled={!hasAccounts || Boolean(sending)}
            aria-busy={sending === "start" || undefined}
            onclick={() => void queueAction("start")}
          >
            <Icon name="play" /><span>Start queue</span>
          </button>
        {/if}
      {/if}

      {#if data.presets.length > 0}
        <label class="inline-select">
          <span>Preset</span>
          <select
            data-queue-preset
            disabled={isRunning || !allow || Boolean(sending)}
            value={currentPresetValue()}
            onchange={(e) => void handlePresetChange(e)}
          >
            <option value="">Load preset…</option>
            {#each data.presets as preset (preset)}
              <option value={preset}>{preset}</option>
            {/each}
          </select>
        </label>
      {/if}
    </div>

    {#if activeSaid}
      <p class={`said${activeSaid.bad ? " bad" : ""}`} role="status">
        {activeSaid.text}
      </p>
    {/if}

    <p class="quiet queue-meta">
      Stagger {data.config.delayBetweenLaunchesSeconds}s · Between squads{" "}
      {data.config.delayBetweenStepsSeconds}s · Timeout{" "}
      {data.config.timeoutMinutes}m
    </p>
  </section>

  {#if hasAccounts || stepRows.length > 0}
    {#each stepRows as row (`step-${row.stepIdx}`)}
      <article
        class={`sheet panel squad${row.isActive ? " active" : ""}`}
        data-key={`step-${row.stepIdx}`}
      >
        <div class="title">
          <h3>{row.stepIdx + 1}. {row.step.name}</h3>
          <StateBadge
            kind={queueStepTone(row.step.status)}
            text={row.step.status}
          />
        </div>

        <div class="squad-script">
          <span title={row.step.scriptPath ?? ""}>
            <Icon name="scripts" /><span>{row.stepScript}</span>
          </span>
          {#if editable}
            <div class="acts">
              <button
                type="button"
                class="btn"
                data-queue-pick={row.stepIdx}
                onclick={() => chooseStepScript(row.stepIdx, null)}
              >
                <Icon name="scripts" />
                <span>
                  {row.step.scriptPath ? "Change script" : "Choose script"}
                </span>
              </button>
              {#if row.step.scriptPath}
                <button
                  type="button"
                  class="btn quietly"
                  data-queue-clear={row.stepIdx}
                  onclick={() => clearStepScript(row.stepIdx, null)}
                >
                  Clear
                </button>
              {/if}
            </div>
          {/if}
        </div>

        {#if row.members.length > 0}
          <ul class="fleet-list compact">
            {#each row.members as mRow (`${row.stepIdx}:${mRow.memIdx}:${mRow.member.username}`)}
              <li data-key={`${row.stepIdx}:${mRow.member.username}`}>
                <div class="queue-member">
                  <b class="priv">{mRow.member.label}</b>
                  <span
                    class="queue-script"
                    title={mRow.member.scriptPath || row.step.scriptPath || ""}
                  >
                    {mRow.member.scriptLabel}
                  </span>
                </div>
                <div class="queue-status">
                  <StateBadge
                    kind={queueMemberTone(mRow.member.status)}
                    text={mRow.member.status}
                  />
                </div>
                {#if editable}
                  <div class="acts">
                    <button
                      type="button"
                      class="btn quietly"
                      data-queue-pick={row.stepIdx}
                      data-queue-member={mRow.memIdx}
                      onclick={() => chooseStepScript(row.stepIdx, mRow.memIdx)}
                    >
                      <Icon name="scripts" /><span>Script</span>
                    </button>
                    {#if mRow.custom}
                      <button
                        type="button"
                        class="btn quietly"
                        data-queue-clear={row.stepIdx}
                        data-queue-member={mRow.memIdx}
                        aria-label={`Use squad script for ${mRow.member.label}`}
                        onclick={() => clearStepScript(row.stepIdx, mRow.memIdx)}
                      >
                        <Icon name="x" />
                      </button>
                    {/if}
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        {:else}
          <p class="quiet">
            No accounts in this squad. Add members in Turu: Army › Army Queue.
          </p>
        {/if}
      </article>
    {/each}
  {:else}
    <section class="sheet empty">
      <h2>No squads configured</h2>
      <p>
        Create squads and pick accounts in Turu: Army › Army Queue, or load a
        preset above.
      </p>
    </section>
  {/if}
{/if}
