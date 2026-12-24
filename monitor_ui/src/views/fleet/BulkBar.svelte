<script lang="ts">
  import Icon from "../../components/Icon.svelte";
  import LoadoutDialog from "../../components/LoadoutDialog.svelte";
  import { commands } from "../../lib/commands.svelte";
  import { plural } from "../../lib/format";
  import {
    BULK_MORE,
    BULK_PRIMARY,
    commandId,
    EQUIP_SET,
    LOAD,
    nameOf,
    roomless,
    type CommandDef,
    type TextFragment,
  } from "../../lib/model";
  import { picker } from "../../lib/picker.svelte";
  import { monitor } from "../../lib/state.svelte";
  import { notAllEquipReport } from "../../lib/vault";

  let { visible }: { visible: boolean } = $props();

  let moreBtnEl: HTMLButtonElement | undefined = $state();
  let moreMenuEl: HTMLDivElement | undefined = $state();
  let loadoutDialog: LoadoutDialog | undefined = $state();

  let primaryActions = $derived(
    BULK_PRIMARY.map((cmd) => ({
      cmd,
      count: monitor.chosenFor(cmd).length,
    })).filter((entry) => entry.count > 0),
  );

  let moreActions = $derived(
    BULK_MORE.map((cmd) => ({
      cmd,
      count: monitor.chosenFor(cmd).length,
    })).filter((entry) => entry.count > 0),
  );

  let activeJob = $derived.by(() => {
    const j = commands.job;
    if (!j) return null;
    const waits = j.items.filter((i) => i.state === "wait").length;
    const failed = j.items.filter((i) => i.state === "bad").length;
    const done = j.items.filter((i) => i.state === "ok").length;
    return { job: j, waits, failed, done };
  });

  $effect(() => {
    if (!moreMenuEl) return;
    if (!visible || moreActions.length === 0 || commands.job) {
      if (moreMenuEl.matches(":popover-open")) {
        moreMenuEl.hidePopover();
      }
    }
  });

  function positionMoreMenu(event: ToggleEvent) {
    if (event.newState !== "open" || !moreBtnEl || !moreMenuEl) return;
    const at = moreBtnEl.getBoundingClientRect();
    moreMenuEl.style.maxHeight = `${Math.max(120, at.top - 16)}px`;
    moreMenuEl.style.bottom = `${window.innerHeight - at.top + 8}px`;
    moreMenuEl.style.left = `${Math.max(8, Math.min(at.left, window.innerWidth - 268))}px`;
  }

  function nameFragments(names: readonly string[]): TextFragment[] {
    const out: TextFragment[] = [];
    names.forEach((name, idx) => {
      if (idx > 0) out.push({ text: ", " });
      out.push({ text: name, priv: true });
    });
    return out;
  }

  async function runBulk(command: CommandDef) {
    if (moreMenuEl?.matches(":popover-open")) {
      moreMenuEl.hidePopover();
      moreBtnEl?.focus();
    }
    const list = monitor.chosenFor(command);
    if (list.length === 0) return;

    if (command === LOAD) {
      void picker.openForBots(
        list.map((b) => b.id),
        true,
      );
      return;
    }
    if (command === EQUIP_SET) {
      const to = await loadoutDialog?.chooseLoadout(list);
      if (!to) return;
      const query = new URLSearchParams({ name: to.name });
      if (to.stop) query.set("stop", "1");
      await commands.each(
        { ...command, label: `Equip ${to.label}` },
        to.ids.map((id) => ({
          id,
          route: `${command.route}?${query}`,
          missed: notAllEquipReport,
        })),
      );
      return;
    }

    const title = `${command.label}: ${plural(list.length, "bot")}`;
    const names = nameFragments(list.map(nameOf));

    if (command.asks === "join") {
      const to = await monitor.fill(
        title,
        names,
        [
          {
            name: "map",
            label: "Map",
            type: "text",
            placeholder: "battleon-1234",
            required: true,
            pattern: ".*\\S.*",
            maxLength: 64,
            className: "wide",
            priv: true,
          },
          {
            name: "cell",
            label: "Cell",
            type: "text",
            placeholder: "Enter",
            maxLength: 64,
            className: "pick",
          },
        ],
        "Join",
      );
      if (!to) return;
      const mapVal = String(to.map ?? "");
      const cellVal = String(to.cell ?? "");
      const query = new URLSearchParams({
        map: mapVal,
        ...(cellVal ? { cell: cellVal } : {}),
      });
      await commands.each(
        { ...command, label: `Join ${roomless(mapVal)}` },
        list.map((b) => ({
          id: b.id,
          route: `${command.route}?${query}`,
          missed: (reply) =>
            reply.map != null &&
            roomless(reply.map).toLowerCase() !==
              roomless(mapVal).toLowerCase()
              ? `ended up in ${roomless(reply.map)}`
              : "",
        })),
      );
      return;
    }

    if (command.asks === "goto") {
      const to = await monitor.fill(
        title,
        [
          ...names,
          { text: ". Only works if the player is on the same server." },
        ],
        [
          {
            name: "name",
            label: "Player",
            type: "text",
            required: true,
            pattern: ".*\\S.*",
            maxLength: 64,
            className: "wide",
            priv: true,
          },
        ],
        "Go",
      );
      if (!to) return;
      const targetName = String(to.name ?? "");
      await commands.each(
        command,
        list.map((b) => ({
          id: b.id,
          route: `${command.route}?name=${encodeURIComponent(targetName)}`,
        })),
      );
      return;
    }

    await commands.runMany(list, command);
  }

  function closeJob() {
    commands.clearJob();
    monitor.clearPicked();
  }
</script>

<div
  class="bulk"
  id="bulk"
  role="region"
  aria-label="Selected bots"
  hidden={!visible}
>
  {#if visible}
    {#if activeJob}
      <p>
        <b>{activeJob.job.command.label}</b> {activeJob.done} of {activeJob.job.items.length} done{activeJob.failed
          ? `, ${activeJob.failed} failed`
          : ""}
      </p>
      <ul>
        {#each activeJob.job.items as item (item.id)}
          <li class={item.state} data-key={item.id}>
            {#if item.state === "wait"}
              <i class="spin"></i>
            {:else}
              <Icon name={item.state === "ok" ? "check" : "x"} />
            {/if}
            <b class="priv">{item.name}</b>
            {#if item.why}
              <span>{item.why}</span>
            {/if}
          </li>
        {/each}
      </ul>
      <div class="acts">
        {#if activeJob.failed > 0 && activeJob.waits === 0}
          <button
            type="button"
            class="btn"
            data-key="retry"
            data-do="retry"
            onclick={() => void commands.retry()}
          >
            Retry {activeJob.failed}
          </button>
        {/if}
        <button
          type="button"
          class="btn pri"
          data-key="clear-job"
          data-do="clear-job"
          onclick={closeJob}
        >
          {activeJob.waits > 0 ? "Hide" : "Close"}
        </button>
      </div>
    {:else}
      <p><b>{monitor.picked.size}</b> selected</p>
      <div class="acts">
        {#if primaryActions.length > 0 || moreActions.length > 0}
          {#each primaryActions as { cmd, count } (commandId(cmd))}
            <button
              type="button"
              class={`btn ${cmd.look}`.trim()}
              data-key={commandId(cmd)}
              data-bulk={commandId(cmd)}
              onclick={() => void runBulk(cmd)}
            >
              {#if cmd.icon}
                <Icon name={cmd.icon} />
              {/if}
              <span>{cmd.label}</span>
              {" "}
              {count}
            </button>
          {/each}
          {#if moreActions.length > 0}
            <button
              bind:this={moreBtnEl}
              type="button"
              class="btn"
              data-key="more"
              id="bulkMoreButton"
              popovertarget="bulkMore"
            >
              <Icon name="more" /><span>More</span>
            </button>
          {/if}
        {:else}
          <span>
            {monitor.allowControl
              ? "No actions available for the selected bots."
              : "Control is off in Turu's Options."}
          </span>
        {/if}
      </div>
      <button
        type="button"
        class="btn quietly"
        data-do="clear-picked"
        onclick={() => monitor.clearPicked()}
      >
        Clear
      </button>
    {/if}
  {/if}
</div>

<div
  bind:this={moreMenuEl}
  class="menu above"
  id="bulkMore"
  popover="auto"
  aria-label="More for the selected bots"
  onbeforetoggle={positionMoreMenu}
>
  {#each moreActions as { cmd, count } (commandId(cmd))}
    <button
      type="button"
      class={`item ${cmd.look}`.trim()}
      data-key={commandId(cmd)}
      data-bulk={commandId(cmd)}
      onclick={() => void runBulk(cmd)}
    >
      {#if cmd.icon}
        <Icon name={cmd.icon} />
      {/if}
      <span>{cmd.label}</span>
      <em>{count}</em>
    </button>
  {/each}
</div>

<LoadoutDialog bind:this={loadoutDialog} />
