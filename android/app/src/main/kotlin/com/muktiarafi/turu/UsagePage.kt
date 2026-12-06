package com.muktiarafi.turu

import android.os.SystemClock
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.muktiarafi.turu.models.CoolingLevel

/** Numbers that change in place keep their width (tabular figures). */
private fun TextStyle.tabular() = copy(fontFeatureSettings = "tnum")

/** A dash for what isn't known: never a 0 that would read as "nothing". */
private const val UNKNOWN = "–"

/** Reads every 2 s while the calling screen shows. */
@Composable
private fun Watching(monitor: UsageMonitor) {
    DisposableEffect(monitor) {
        val done = monitor.watch()
        onDispose { done() }
    }
}

/**
 * The Tabs page's line, above New tab (docs/UI.md, "Usage"): Turu's memory against the phone's
 * as a thin bar, and in words, with CPU; one 48-dp target opening Usage, read as one sentence.
 */
@Composable
fun UsageLine(monitor: UsageMonitor, open: () -> Unit) {
    Watching(monitor)
    val now = monitor.now
    val memory = now?.takeIf { it.rows.isNotEmpty() }?.turuMemory?.let(::formatBytes) ?: UNKNOWN
    val phone = now?.phoneTotal?.takeIf { it > 0 }?.let { " of ${formatBytes(it)}" }.orEmpty()
    val cpu = now?.turuCpu?.let(::formatCpu) ?: UNKNOWN
    val tight = now?.tight == true
    val said = buildString {
        append("Turu uses $memory$phone memory and $cpu of CPU.")
        if (tight) append(" The phone is low on memory.")
        append(" Open usage")
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = open)
            .clearAndSetSemantics {
                contentDescription = said
                role = Role.Button
            }
            .padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (tight) {
                    Text("Memory low", style = MaterialTheme.typography.labelMedium, color = Turu.Warning, maxLines = 1)
                    Text(" · ", style = MaterialTheme.typography.labelMedium, color = Turu.Muted)
                }
                Text(
                    "$memory$phone · CPU $cpu",
                    style = MaterialTheme.typography.labelMedium.tabular(),
                    color = Turu.Muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (now != null && now.phoneTotal > 0) {
                MemoryBar(now, Modifier.padding(top = 6.dp).height(4.dp))
            }
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = Turu.Muted, modifier = Modifier.padding(start = 8.dp))
    }
}

/** The phone's memory in three flat parts: Turu's, the rest in use (other apps, Android), available. */
@Composable
private fun MemoryBar(now: UsageNow, modifier: Modifier = Modifier) {
    val total = now.phoneTotal.toFloat().coerceAtLeast(1f)
    Row(modifier.fillMaxWidth().clip(CircleShape).background(Turu.Track)) {
        val turu = (now.turuMemory / total).coerceIn(0f, 1f)
        val others = (now.others / total).coerceIn(0f, 1f - turu)
        if (turu > 0f) Box(Modifier.weight(turu).fillMaxHeight().background(Turu.Accent))
        if (others > 0f) Box(Modifier.weight(others).fillMaxHeight().background(Turu.Muted.copy(alpha = 0.55f)))
        val rest = 1f - turu - others
        if (rest > 0f) Box(Modifier.weight(rest).fillMaxHeight().background(if (now.tight) Turu.Warning.copy(alpha = 0.35f) else Turu.Track))
    }
}

/**
 * Usage (docs/UI.md, "Usage"): what Turu's tabs take of the phone, so the user can tell whether
 * another tab fits and which one is heavy. The totals, the phone's memory, the last hour, then a
 * row per tab, heaviest first; a tap on a tab's row switches to it.
 */
@Composable
fun UsagePage(state: ShellState, monitor: UsageMonitor, select: (Int) -> Unit) {
    Watching(monitor)
    val now = monitor.now
    val history = monitor.history
    val order = remember { RowOrder() }
    Column(Modifier.fillMaxSize()) {
        PageBar("Usage", onBack = { state.back() }, subtitle = "Updated every 2 seconds")
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            item(key = "totals") { Totals(now) }
            item(key = "heat") { Heat(now, monitor.cooling) }
            item(key = "hour") { LastHour(history) }
            item(key = "tabs-heading") {
                Row(Modifier.padding(top = 20.dp, bottom = 4.dp), verticalAlignment = Alignment.Bottom) {
                    Text("By tab", style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
                    Text("Memory", style = MaterialTheme.typography.labelSmall, color = Turu.Muted, textAlign = TextAlign.End, modifier = Modifier.width(MemoryColumn))
                    Text("CPU", style = MaterialTheme.typography.labelSmall, color = Turu.Muted, textAlign = TextAlign.End, modifier = Modifier.width(CpuColumn))
                }
            }
            val readings = now?.rows.orEmpty().associateBy { it.slot }
            val tabs = order.of(state.tabs.tabs, readings)
            items(tabs, key = { it.id }) { tab ->
                TabUsage(tab, readings[tab.id], shown = tab.id == state.tabs.shown, turu = now?.turuMemory ?: 0L) {
                    select(tab.id)
                    state.close()
                }
            }
            item(key = "shell") { ShellUsage(readings[UsageMonitor.SHELL]) }
            item(key = "about") {
                Text(
                    "Memory is each process's share of what it uses (PSS), so the tabs add up. CPU is the share of all " +
                        "${now?.cores ?: "the"} cores. Android doesn't let apps see other apps' CPU.",
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Muted,
                    modifier = Modifier.padding(top = 16.dp),
                )
            }
        }
    }
}

/**
 * The rows' order: heaviest first, the tabs with nothing to show (starting, closed for memory)
 * last. Held for 10 s unless the tabs change, so a row doesn't move under a finger.
 */
private class RowOrder {
    private var ids: List<Int> = emptyList()
    private var at = 0L

    fun of(tabs: List<ShellTab>, readings: Map<Int, UsageRow>): List<ShellTab> {
        val time = SystemClock.elapsedRealtime()
        if (tabs.map { it.id }.toSet() != ids.toSet() || time - at >= HOLD_MS) {
            ids = tabs.sortedWith(compareBy({ readings[it.id]?.memory == null }, { -(readings[it.id]?.memory ?: 0L) }, { it.id })).map { it.id }
            at = time
        }
        val byId = tabs.associateBy { it.id }
        return ids.mapNotNull { byId[it] }
    }

    private companion object {
        const val HOLD_MS = 10_000L
    }
}

private val MemoryColumn = 72.dp
private val CpuColumn = 52.dp

/** The two totals, then the phone's memory bar with what each part is. */
@Composable
private fun Totals(now: UsageNow?) {
    Column(Modifier.padding(top = 4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(24.dp)) {
            Figure(
                "Memory",
                now?.takeIf { it.rows.isNotEmpty() }?.turuMemory?.let(::formatBytes) ?: UNKNOWN,
                when {
                    now == null || now.phoneTotal <= 0 -> "Measuring…"
                    now.partial -> "Some tabs not counted yet · of ${formatBytes(now.phoneTotal)}"
                    else -> "of ${formatBytes(now.phoneTotal)}"
                },
                Modifier.weight(1f),
            )
            Figure(
                "CPU",
                now?.turuCpu?.let(::formatCpu) ?: UNKNOWN,
                if (now?.turuCpu == null) "Measuring…" else "of all ${now.cores} cores",
                Modifier.weight(1f),
            )
        }
        if (now != null && now.phoneTotal > 0) {
            MemoryBar(now, Modifier.padding(top = 14.dp).height(8.dp))
            Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                Key(Turu.Accent, "Turu", formatBytes(now.turuMemory))
                Key(Turu.Muted.copy(alpha = 0.55f), "Other apps", formatBytes(now.others))
                Key(if (now.tight) Turu.Warning else Turu.Track, if (now.tight) "Available, low" else "Available", formatBytes(now.phoneAvailable))
            }
            if (now.tight) {
                Text(
                    "The phone is low on memory. Android may close tabs; Turu will reopen them.",
                    style = MaterialTheme.typography.bodySmall,
                    color = Turu.Warning,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
        }
    }
}

/** Android's thermal statuses by number (`PowerManager.THERMAL_STATUS_*`). */
private val HeatNames = listOf("Normal", "Light", "Moderate", "Severe", "Critical", "Emergency", "Shutdown")

/**
 * How hot the phone is (Android's thermal status) and what Turu does about it: drawing the tab on
 * screen more lightly while it's hot or Battery Saver is on (docs/THERMAL_PROPOSAL.md).
 */
@Composable
private fun Heat(now: UsageNow?, cooling: Cooling) {
    val status = now?.thermal ?: -1
    val name = HeatNames.getOrNull(status) ?: UNKNOWN
    val saver = now?.batterySaver == true
    val under = when {
        cooling.level != CoolingLevel.NONE -> "Turu draws the tab on screen more lightly until the phone cools"
        cooling.batterySaver -> "Battery Saver is on: Turu draws the tab on screen more lightly"
        now == null -> "Measuring…"
        status < 0 -> "This phone doesn't report it (Android 10 and later do)"
        saver -> "Battery Saver is on"
        else -> null
    }
    Column(Modifier.padding(top = 16.dp).semantics(mergeDescendants = true) {}) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Phone heat", style = MaterialTheme.typography.labelMedium, color = Turu.Muted, modifier = Modifier.weight(1f))
            Text(name, style = MaterialTheme.typography.labelMedium, color = if (status >= 2) Turu.Warning else Turu.Text, maxLines = 1)
        }
        if (under != null) {
            Text(under, style = MaterialTheme.typography.bodySmall, color = Turu.Muted, modifier = Modifier.padding(top = 2.dp))
        }
    }
}

@Composable
private fun Figure(label: String, value: String, under: String, modifier: Modifier) {
    Column(modifier.semantics(mergeDescendants = true) {}) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = Turu.Muted)
        Text(value, style = MaterialTheme.typography.headlineSmall.tabular(), maxLines = 1)
        Text(under, style = MaterialTheme.typography.bodySmall, color = Turu.Muted, maxLines = 2)
    }
}

/** A part of the bar: its colour, its name and size. */
@Composable
private fun Key(color: Color, label: String, value: String) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.semantics(mergeDescendants = true) {}) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(color))
        Spacer(Modifier.width(6.dp))
        Text("$label ", style = MaterialTheme.typography.labelSmall, color = Turu.Muted, maxLines = 1)
        Text(value, style = MaterialTheme.typography.labelSmall.tabular(), maxLines = 1)
    }
}

/** The last hour, a point a minute: memory and CPU as two thin lines, each with its highest. */
@Composable
private fun LastHour(points: List<UsagePoint>) {
    Column(Modifier.padding(top = 20.dp)) {
        Text("Last hour", style = MaterialTheme.typography.titleSmall)
        if (points.size < 2) {
            Text(
                "The last hour fills in as Turu runs, a point a minute.",
                style = MaterialTheme.typography.bodySmall,
                color = Turu.Muted,
                modifier = Modifier.padding(top = 6.dp),
            )
            return@Column
        }
        val peakMemory = points.mapNotNull { it.memory }.maxOrNull()
        val peakCpu = points.mapNotNull { it.cpu }.maxOrNull()
        Trace("Memory", peakMemory?.let { "highest ${formatBytes(it)}" } ?: UNKNOWN, points.map { it.memory?.toFloat() }, Turu.Accent)
        Trace("CPU", peakCpu?.let { "highest ${formatCpu(it)}" } ?: UNKNOWN, points.map { it.cpu }, Turu.Success)
        Text("${points.size} minutes", style = MaterialTheme.typography.labelSmall, color = Turu.Muted, modifier = Modifier.padding(top = 4.dp))
    }
}

/** One line of the last hour, scaled to its own highest; a gap where a minute has no value. */
@Composable
private fun Trace(label: String, peak: String, values: List<Float?>, color: Color) {
    Row(Modifier.padding(top = 10.dp).semantics(mergeDescendants = true) {}) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = Turu.Muted, modifier = Modifier.weight(1f))
        Text(peak, style = MaterialTheme.typography.labelMedium.tabular(), color = Turu.Muted)
    }
    val top = values.filterNotNull().maxOrNull()?.takeIf { it > 0f } ?: 1f
    Canvas(Modifier.fillMaxWidth().height(36.dp).padding(top = 4.dp)) {
        val step = size.width / (values.size - 1).coerceAtLeast(1)
        drawLine(Turu.Track, Offset(0f, size.height), Offset(size.width, size.height), strokeWidth = 1.dp.toPx())
        val y = { v: Float -> size.height - v / top * (size.height - 2.dp.toPx()) }
        values.zipWithNext().forEachIndexed { i, (a, b) ->
            if (a == null || b == null) return@forEachIndexed
            drawLine(color, Offset(i * step, y(a)), Offset((i + 1) * step, y(b)), strokeWidth = 1.5.dp.toPx(), cap = StrokeCap.Round)
        }
        // A minute between gaps has no line to sit on: a dot.
        values.forEachIndexed { i, v ->
            if (v != null && values.getOrNull(i - 1) == null && values.getOrNull(i + 1) == null) {
                drawCircle(color, radius = 2.dp.toPx(), center = Offset(i * step, y(v)))
            }
        }
    }
}

/** A tab's row: who, what it's doing when it has no figures, its memory and CPU in fixed columns. */
@Composable
private fun TabUsage(tab: ShellTab, row: UsageRow?, shown: Boolean, turu: Long, onClick: () -> Unit) {
    val state = when {
        tab.held != null -> "Closed for memory"
        tab.down != null -> "Starting…"
        row == null -> "Measuring…"
        shown -> "On screen"
        else -> null
    }
    val memory = row?.memory?.let(::formatBytes) ?: UNKNOWN
    val cpu = row?.cpu?.let(::formatCpu) ?: UNKNOWN
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .clip(MaterialTheme.shapes.medium)
            .background(selectionTint(shown))
            .clickable(onClickLabel = "Switch to ${tab.label}", onClick = onClick)
            // Said once: the row's texts aren't read again after it.
            .clearAndSetSemantics {
                contentDescription = "${tab.label}: ${state?.let { "$it, " }.orEmpty()}memory $memory, CPU $cpu"
            }
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Avatar(tab.label, 32.dp, tab)
        Column(Modifier.weight(1f).padding(start = 12.dp)) {
            Text(tab.label, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (state != null) {
                Text(state, style = MaterialTheme.typography.bodySmall, color = if (tab.held != null) Turu.Danger else Turu.Muted, maxLines = 1)
            }
            val share = row?.memory?.takeIf { turu > 0 }?.let { it.toFloat() / turu }
            if (share != null) {
                Box(Modifier.padding(top = 4.dp).fillMaxWidth().height(2.dp).clip(CircleShape).background(Turu.Track)) {
                    Box(Modifier.fillMaxWidth(share.coerceIn(0f, 1f)).fillMaxHeight().background(Turu.Accent.copy(alpha = 0.7f)))
                }
            }
        }
        Text(memory, style = MaterialTheme.typography.bodyMedium.tabular(), textAlign = TextAlign.End, maxLines = 1, modifier = Modifier.width(MemoryColumn))
        Text(cpu, style = MaterialTheme.typography.bodyMedium.tabular(), textAlign = TextAlign.End, maxLines = 1, modifier = Modifier.width(CpuColumn))
    }
}

/** The shell's own process (the rail and these screens): counted, muted, not a tab to switch to. */
@Composable
private fun ShellUsage(row: UsageRow?) {
    Column {
        HorizontalDivider(color = Turu.Edge.copy(alpha = 0.35f), modifier = Modifier.padding(top = 4.dp))
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 8.dp).semantics(mergeDescendants = true) {},
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Turu app", style = MaterialTheme.typography.bodyMedium, color = Turu.Muted)
                Text("The side bar and these screens", style = MaterialTheme.typography.bodySmall, color = Turu.Muted)
            }
            Text(row?.memory?.let(::formatBytes) ?: UNKNOWN, style = MaterialTheme.typography.bodyMedium.tabular(), color = Turu.Muted, textAlign = TextAlign.End, modifier = Modifier.width(MemoryColumn))
            Text(row?.cpu?.let(::formatCpu) ?: UNKNOWN, style = MaterialTheme.typography.bodyMedium.tabular(), color = Turu.Muted, textAlign = TextAlign.End, modifier = Modifier.width(CpuColumn))
        }
    }
}
