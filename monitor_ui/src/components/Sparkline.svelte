<script lang="ts">
  import type {
    LargeChartData,
    MemoryChartData,
    TraceData,
  } from "../lib/charts";

  let {
    trace = null,
    large = null,
    memory = null,
  }: {
    trace?: TraceData | null;
    large?: LargeChartData | null;
    memory?: MemoryChartData | null;
  } = $props();
</script>

{#if trace}
  <svg
    class="trace"
    viewBox={`0 0 ${trace.width} ${trace.height}`}
    width={trace.width}
    height={trace.height}
    role="img"
    aria-label={trace.label}
  >
    <title>{trace.label}</title>
    <line
      x1="1"
      x2={trace.width - 1}
      y1={trace.height - 3}
      y2={trace.height - 3}
    />
    {#each trace.polylines as pts, idx (idx)}
      <polyline points={pts} />
    {/each}
    {#each trace.dots as dot, idx (idx)}
      <circle class={dot.kind} r="2.5" cx={dot.cx} cy={dot.cy} />
    {/each}
  </svg>
{:else if large}
  {#if large.empty}
    <p class="quiet">
      Nothing known yet. A point is added every minute while the bot plays.
    </p>
  {:else}
    <div class="chart" role="img" aria-label={large.label}>
      <svg
        class="plot"
        viewBox={`0 0 ${large.width} ${large.height}`}
        preserveAspectRatio="none"
      >
        {#each large.gridY as y (y)}
          <line x1="0" x2={large.width} y1={y} y2={y} />
        {/each}
        {#each large.polylines as pts, idx (idx)}
          <polyline points={pts} />
        {/each}
      </svg>
      <svg class="marks" height={large.height} width="100%">
        {#each large.marks as mark, idx (idx)}
          <svg x={mark.xPct} y={mark.y} overflow="visible">
            <circle class={mark.kind} r="4" />
          </svg>
        {/each}
      </svg>
      <svg
        class="hits"
        viewBox={`0 0 ${large.width} ${large.height}`}
        preserveAspectRatio="none"
      >
        {#each large.hits as hit, idx (idx)}
          <rect x={hit.x} y="0" width={hit.width} height={large.height}>
            <title>{hit.title}</title>
          </rect>
        {/each}
      </svg>
    </div>
    <div class="axis">
      <span>{large.fromLabel}</span>
      <span>
        {large.captionPrefix}{#if large.captionPriv}<span class="priv">{large.captionPriv}</span>{/if}{large.captionSuffix}
      </span>
      <span>now</span>
    </div>
  {/if}
{:else if memory}
  <div class="chart low" role="img" aria-label={memory.words}>
    <svg
      class="plot"
      viewBox={`0 0 ${memory.width} ${memory.height}`}
      preserveAspectRatio="none"
    >
      <line
        x1="0"
        x2={memory.width}
        y1={memory.height - 2}
        y2={memory.height - 2}
      />
      <polyline points={memory.pointsAttr} />
    </svg>
  </div>
  <div class="axis">
    <span>{memory.fromLabel}</span>
    <span>{memory.words}</span>
    <span>now</span>
  </div>
{/if}
