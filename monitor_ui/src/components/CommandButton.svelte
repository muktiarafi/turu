<script lang="ts">
  import { commands, SLOW_MS } from "../lib/commands.svelte";
  import { machineOf, START, type CommandDef } from "../lib/model";
  import { scriptOptions } from "../lib/scriptOptions.svelte";
  import { monitor } from "../lib/state.svelte";
  import type { BotEntry } from "../lib/types";
  import Icon from "./Icon.svelte";

  let {
    bot,
    command,
    filled = true,
    onRun,
  }: {
    bot: BotEntry;
    command: CommandDef;
    filled?: boolean;
    onRun?: (bot: BotEntry, command: CommandDef) => void;
  } = $props();

  let sent = $derived(commands.sentAt(bot.id, command.route));
  let slow = $derived(sent != null && monitor.nowPerf - sent > SLOW_MS);
  let look = $derived(command.look === "pri" && !filled ? "" : command.look);
  let label = $derived(slow ? `Waiting for ${machineOf(bot)}` : command.label);

  function handleClick() {
    if (sent != null) return;
    if (onRun) {
      onRun(bot, command);
    } else if (command.route === START.route) {
      void scriptOptions.startBot(bot);
    } else {
      void commands.run(bot, command);
    }
  }
</script>

<button
  type="button"
  class={`btn ${look}${slow ? " slow" : ""}`.trim()}
  data-command={command.route}
  data-id={bot.id}
  data-key={command.key ?? command.route}
  aria-busy={sent != null ? "true" : undefined}
  onclick={handleClick}
>
  {#if command.icon}
    <Icon name={command.icon} />
  {/if}
  <span>{label}</span>
</button>
