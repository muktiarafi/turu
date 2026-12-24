<script lang="ts">
  import Bar from "../../components/Bar.svelte";
  import Sparkline from "../../components/Sparkline.svelte";
  import { computeMemoryChart } from "../../lib/charts";
  import { processLabelInfo } from "../../lib/fleetViews";
  import { plural } from "../../lib/format";
  import {
    formatBytes,
    formatCpu,
    formatGb,
    formatRange,
    machineName,
    memoryOf,
    SYSTEMS,
  } from "../../lib/machines";
  import { monitor } from "../../lib/state.svelte";
  import type { MachineSnapshot } from "../../lib/types";

  function machineFlag(
    host: string,
    about: "memory" | "container" | "cpu" | "growth",
  ): "bad" | "warn" | "" {
    return (
      monitor.machineTroubles.find((t) => t.host === host && t.about === about)
        ?.kind ?? ""
    );
  }

  function procFlag(
    host: string,
    procId: string | null | undefined,
    about: "container" | "growth",
  ): "bad" | "warn" | "" {
    return (
      monitor.machineTroubles.find(
        (t) => t.host === host && t.id === procId && t.about === about,
      )?.kind ?? ""
    );
  }

  function memoryChartFor(m: MachineSnapshot) {
    const points = monitor.machineHours.get(m.host)?.points ?? [];
    if (points.length < 2) return null;
    const minFree = Math.min(...points.map((p) => p[2]));
    const words = `${formatRange(points[0][1], points[points.length - 1][1])}; at least ${formatBytes(minFree)} was free`;
    return computeMemoryChart(points, words);
  }

  let machineCards = $derived(
    monitor.machines.map((machine, mIdx) => ({
      machine,
      key: `${mIdx}:${machine.host}`,
      cpuFlag: machineFlag(machine.host, "cpu"),
      memFlag: machineFlag(machine.host, "memory"),
      ctrFlag: machineFlag(machine.host, "container"),
      singleContainer:
        machine.turu.length === 1 ? (machine.turu[0].container ?? null) : null,
      memChart: memoryChartFor(machine),
      procRows: machine.turu.map((proc, idx) => {
        const memBytes = memoryOf(proc);
        return {
          proc,
          key: `${idx}:${proc.id ?? "this"}`,
          labelInfo: processLabelInfo(proc, monitor.bots),
          ctrKind: procFlag(machine.host, proc.id, "container"),
          growthKind: procFlag(machine.host, proc.id, "growth"),
          memBytes,
          peakBytes: Math.max(proc.peakFootprint ?? proc.peakRss, memBytes),
        };
      }),
    })),
  );
</script>

{#if machineCards.length === 0}
  <div class="sheet empty">
    <h2>No readings yet</h2>
    <p>CPU and memory stats appear within a minute after Turu starts.</p>
  </div>
{:else}
  <h2 class="sr">Machines</h2>
  {#each machineCards as card (card.key)}
    <article class="sheet machine" data-key={card.machine.host}>
      <h2>
        {machineName(card.machine)}<small
          >{card.machine.osVersion ??
            SYSTEMS.get(card.machine.os) ??
            card.machine.os}</small
        >
      </h2>

      <div class="meters">
        {#if !(card.machine.os === "android" && card.machine.cpuPercent == null)}
          <div class="meter">
            <p>
              <span>CPU</span>
              <span class={card.cpuFlag || undefined}>
                <b>{formatCpu(card.machine.cpuPercent)}</b> of{" "}
                {plural(card.machine.cores, "core")}
              </span>
            </p>
            <Bar
              share={(card.machine.cpuPercent ?? 0) / 100}
              kind={card.cpuFlag || "act"}
            />
          </div>
        {/if}

        <div class="meter">
          <p>
            <span>Memory</span>
            <span class={card.memFlag || undefined}>
              <b>{formatBytes(card.machine.memoryAvailable)}</b> free of{" "}
              {formatGb(card.machine.memoryTotal)} GB
            </span>
          </p>
          <Bar
            share={card.machine.memoryTotal > 0
              ? 1 - card.machine.memoryAvailable / card.machine.memoryTotal
              : 0}
            kind={card.memFlag || "act"}
          />
        </div>

        {#if card.singleContainer}
          <div class="meter">
            <p>
              <span>Container</span>
              <span class={card.ctrFlag || undefined}>
                <b>{formatGb(card.singleContainer.used)} GB</b> of{" "}
                {formatGb(card.singleContainer.limit)} GB
              </span>
            </p>
            <Bar
              share={card.singleContainer.limit > 0
                ? card.singleContainer.used / card.singleContainer.limit
                : 0}
              kind={card.ctrFlag || "act"}
            />
          </div>
        {/if}
      </div>

      <h3>Turu's memory, last hour</h3>
      {#if card.memChart}
        <Sparkline memory={card.memChart} />
      {:else}
        <p class="quiet">History collects one data point per minute.</p>
      {/if}

      <div class="scroll">
        <table>
          <thead>
            <tr>
              <th scope="col">Process</th>
              <th scope="col" class="num">CPU</th>
              <th scope="col" class="num">Memory</th>
              <th scope="col" class="num">Peak</th>
            </tr>
          </thead>
          <tbody>
            {#each card.procRows as row (row.key)}
              <tr data-key={row.proc.id ?? "this"}>
                <td>
                  {#if row.labelInfo.privTitle}
                    <b class="priv">{row.labelInfo.title}</b>
                  {:else}
                    <b>{row.labelInfo.title}</b>
                  {/if}
                  {#if row.labelInfo.runners.length > 0}
                    <small>
                      {#each row.labelInfo.runners as runner, rIdx (rIdx)}
                        {#if rIdx > 0}{", "}{/if}<span class="priv">{runner}</span>
                      {/each}
                    </small>
                  {/if}
                  {#if row.proc.container || row.proc.footprint != null}
                    <small>
                      {#if row.proc.container}
                        <span class={row.ctrKind || undefined}>
                          container {formatGb(row.proc.container.used)} of{" "}
                          {formatGb(row.proc.container.limit)} GB
                        </span>{#if row.proc.footprint != null}{", "}{/if}
                      {/if}
                      {#if row.proc.footprint != null}
                        resident {formatBytes(row.proc.rss)}
                      {/if}
                    </small>
                  {/if}
                </td>
                <td class="num">{formatCpu(row.proc.cpuPercent)}</td>
                <td class={`num${row.growthKind ? ` ${row.growthKind}` : ""}`}>
                  {formatBytes(row.memBytes)}
                </td>
                <td class="num">{formatBytes(row.peakBytes)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </article>
  {/each}

  <p class="quiet">
    Per-process CPU is shown relative to a single core (so it can exceed 100%).
    Machine CPU is across all cores.
  </p>
{/if}
