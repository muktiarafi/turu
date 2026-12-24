package com.muktiarafi.turu

import android.app.ActivityManager
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.muktiarafi.turu.models.CoolingLevel
import java.io.File
import java.util.concurrent.Executors

/**
 * One process's reading: its PSS (null when `smaps_rollup` couldn't be read), and its CPU time so
 * far (null when unknown), taken at [at] (`elapsedRealtime`, ms).
 */
data class ProcReading(val pss: Long?, val cpuMs: Long?, val at: Long)

/** A tab's, or the shell's ([slot] 0), figures now: null where unknown (shown as a dash, never 0). */
@Immutable
data class UsageRow(val slot: Int, val memory: Long?, val cpu: Float?)

/**
 * What Usage shows now (docs/UI.md, "Usage"): Turu's processes, the phone's memory beside them.
 * [turuMemory] adds up the PSS of the processes that gave one; [partial] when one up didn't.
 * [turuCpu] is the share of all the phone's cores, null until a second reading.
 */
@Immutable
data class UsageNow(
    val rows: List<UsageRow>,
    val turuMemory: Long,
    val partial: Boolean,
    val turuCpu: Float?,
    val phoneTotal: Long,
    val phoneAvailable: Long,
    /** Available memory is under twice the level where Android starts closing apps. */
    val tight: Boolean,
    val cores: Int,
    /** Android's thermal status (`Thermal.status`: 0 none to 6 shutdown, -1 unknown). */
    val thermal: Int = -1,
    val batterySaver: Boolean = false,
) {
    /** What the rest of the phone uses (other apps, Android): what's neither Turu's nor available. */
    val others: Long get() = (phoneTotal - phoneAvailable - turuMemory).coerceAtLeast(0)
}

/**
 * A minute of the last hour: Turu's memory, and its CPU over that minute; null for a minute with
 * no reading, or whose total missed a tab (a gap in the line, not a dip).
 */
@Immutable
data class UsagePoint(val at: Long, val memory: Long?, val cpu: Float?)

/**
 * Why the tab on screen draws more lightly, as it was told: the phone's heat ([level], after Cool
 * Down When Hot) and Battery Saver (after Draw Lightly in Battery Saver).
 */
@Immutable
data class Cooling(val level: CoolingLevel, val batterySaver: Boolean)

/** `Pss:` from `smaps_rollup`, in bytes (it gives kB); null when missing. */
fun parsePss(smapsRollup: String): Long? =
    smapsRollup.lineSequence().firstNotNullOfOrNull { line ->
        line.removePrefix("Pss:").takeIf { it.length < line.length }
    }?.trim()?.removeSuffix("kB")?.trim()?.toLongOrNull()?.times(1024)

/**
 * The share of the phone's [cores] used between two readings, in percent (0 to 100); null when
 * either lacks its CPU time, no time passed, or the time went down (the process started again).
 */
fun cpuShare(before: ProcReading, now: ProcReading, cores: Int): Float? {
    val used = (now.cpuMs ?: return null) - (before.cpuMs ?: return null)
    val elapsed = now.at - before.at
    if (used < 0 || elapsed <= 0 || cores <= 0) return null
    return (used * 100f / (elapsed * cores)).coerceIn(0f, 100f)
}

/**
 * Turu's figures from each process's reading now and its reading before (by slot; 0 is the
 * shell). Memory adds up the PSS given; CPU adds up each process's share, and is null while any
 * process up has no share yet (the first reading), so a total never leaves one out silently.
 */
fun totals(now: Map<Int, ProcReading>, before: Map<Int, ProcReading>, cores: Int): Triple<List<UsageRow>, Long, Float?> {
    val rows = now.entries.sortedBy { it.key }.map { (slot, reading) ->
        UsageRow(slot, reading.pss, before[slot]?.let { cpuShare(it, reading, cores) })
    }
    val memory = rows.sumOf { it.memory ?: 0L }
    val cpu = if (rows.isNotEmpty() && rows.all { it.cpu != null }) rows.sumOf { it.cpu!!.toDouble() }.toFloat().coerceAtMost(100f) else null
    return Triple(rows, memory, cpu)
}

/** "640 MB", "1.6 GB". */
fun formatBytes(bytes: Long): String {
    val mb = bytes / (1024.0 * 1024.0)
    return if (mb < 1000) "${mb.toInt()} MB" else "%.1f GB".format(java.util.Locale.ROOT, mb / 1024.0)
}

/** "38%"; "<1%" for a little, so a busy-but-light tab doesn't read as idle. */
fun formatCpu(percent: Float): String = when {
    percent <= 0f -> "0%"
    percent < 1f -> "<1%"
    else -> "${percent.toInt()}%"
}

/**
 * The last hour from each tab's own minutes (by slot, oldest first, as `ToClient::UsageHour` gives
 * them), as [HOUR_POINTS] points a minute apart, the last at [now] (`elapsedRealtime`).
 *
 * A minute takes each tab's latest reading in the [MINUTE_REACH] before it, so a tab whose minute
 * drifts across the grid doesn't leave a hole. A tab counts from its first reading on (a tab that
 * started later wasn't there before; one with no reading yet counts at the newest minute); a
 * minute where a tab that counts has no reading is a gap, not a dip. Memory adds the tabs' PSS and [shellPss] (the shell's own, as read now: it
 * keeps no minutes, as Android pauses it in the background). CPU is the tabs' share of the [cores]
 * since each one's reading before, null while one has none. The empty minutes before the first
 * reading are left out.
 */
fun lastHour(hours: Map<Int, List<ProcReading>>, shellPss: Long?, cores: Int, now: Long): List<UsagePoint> {
    val points = (HOUR_POINTS - 1 downTo 0).map { back ->
        val at = now - back * MINUTE_MS
        val counted = hours.values.filter { it.firstOrNull()?.let { first -> first.at <= at } ?: (back == 0) }
        if (counted.isEmpty()) return@map UsagePoint(at, null, null)
        val here = counted.map { minutes -> minutes.indexOfLast { it.at in (at - MINUTE_REACH + 1)..at } }
        if (here.any { it < 0 }) return@map UsagePoint(at, null, null)
        val readings = counted.zip(here) { minutes, i -> minutes[i] }
        val memory = if (readings.any { it.pss == null }) null else readings.sumOf { it.pss!! } + (shellPss ?: 0L)
        val shares = counted.zip(here) { minutes, i -> minutes.getOrNull(i - 1)?.let { cpuShare(it, minutes[i], cores) } }
        val cpu = if (shares.any { it == null }) null else shares.sumOf { it!!.toDouble() }.toFloat().coerceAtMost(100f)
        UsagePoint(at, memory, cpu)
    }
    return points.dropWhile { it.memory == null && it.cpu == null }
}

/** A minute, in ms; the last hour's points. */
const val MINUTE_MS = 60_000L
const val HOUR_POINTS = 60

/** How far back a minute looks for a tab's reading: a minute and a half. */
const val MINUTE_REACH = 90_000L

/**
 * Reads Turu's processes for Usage: each tab answers for itself over the shell's link
 * (`ToClient::Usage`: a process reads its own `/proc/self` in any build, where another's may be closed),
 * the shell reads its own, and Android gives the phone's memory. Every 2 s while a screen [watch]es
 * and the activity is on screen; nothing otherwise. The last hour is each tab's own
 * (`ToClient::UsageHour`, its memory log's minute), asked when a screen starts watching and each
 * minute after, so it has no gaps for the time the shell's process was paused.
 */
class UsageMonitor(private val context: Context, private val askSlots: () -> Unit, private val askHour: () -> Unit) {
    var now by mutableStateOf<UsageNow?>(null)
        private set

    /** The last hour ([lastHour]). */
    var history by mutableStateOf<List<UsagePoint>>(emptyList())
        private set

    /** Why the tab on screen draws more lightly (`ShellAction.cooling`), shown with the phone's heat. */
    var cooling by mutableStateOf(Cooling(CoolingLevel.NONE, false))

    private val main = Handler(Looper.getMainLooper())

    /** /proc and Android's memory are read here, off the main thread. */
    private val reader = Executors.newSingleThreadExecutor { Thread(it, "Turu Usage") }
    private val cores = Runtime.getRuntime().availableProcessors()
    private var watchers = 0
    private var running = false

    /** The activity is on screen: off it, nothing shows the figures, so nothing is read. */
    private var foreground = true

    /** The latest reading of each process (by slot, 0 the shell), and the one each CPU share runs from. */
    private val latest = HashMap<Int, ProcReading>()
    private val shares = HashMap<Int, ProcReading>()
    private val lastCpu = HashMap<Int, Float>()

    /** Each tab's last hour, as it last gave it, and when it was last asked. */
    private val hours = HashMap<Int, List<ProcReading>>()
    private var hourAsked = 0L

    /** The tabs asked for their hour that haven't answered yet: the hour waits for them all. */
    private val hourWaiting = HashSet<Int>()

    /** When the latest of [hours] came: the hour ends there, as a tab's newest minute may be one old by then. */
    private var hourAt = 0L

    /** The phone's memory, as last read. */
    private var phone: ActivityManager.MemoryInfo? = null

    /** The phone's thermal status and Battery Saver, as last read. */
    private var heat = -1 to false

    /** The tabs whose figures count: up, not starting or held ([tabs]). */
    private var up: Set<Int> = emptySet()

    /** A tab is starting: its process will count, so a total now would leave it out. */
    private var starting = false

    /** This round's: the slots asked and not answered yet, and whether the shell's own reading is in. */
    private val waiting = HashSet<Int>()
    private var shellIn = false

    private val watched: Boolean get() = watchers > 0 && foreground

    private val tick = object : Runnable {
        override fun run() {
            if (!running || !watched) return
            val at = SystemClock.elapsedRealtime()
            if (hourAsked == 0L || at - hourAsked >= MINUTE_MS) {
                hourAsked = at
                hourWaiting.clear()
                hourWaiting += up
                main.removeCallbacks(composeHour)
                main.postDelayed(composeHour, ANSWER_TIMEOUT_MS)
                askHour()
            }
            waiting.clear()
            waiting += up
            shellIn = false
            askSlots()
            readShell()
            // Every answer in composes at once; one that's late waits for the next round.
            main.removeCallbacks(compose)
            main.postDelayed(compose, ANSWER_TIMEOUT_MS)
            main.postDelayed(this, WATCHED_MS)
        }
    }
    private val compose = Runnable { compose() }
    private val composeHour = Runnable { composeHour() }

    fun start() {
        if (running) return
        running = true
        main.post(tick)
    }

    fun stop() {
        running = false
        main.removeCallbacks(tick)
        main.removeCallbacks(compose)
        main.removeCallbacks(composeHour)
        reader.shutdownNow()
    }

    /** The activity came on screen or left it ([foreground]). */
    fun foreground(on: Boolean) {
        if (foreground == on) return
        foreground = on
        if (on) {
            if (watchers > 0) restart()
        } else {
            cancelPending()
        }
    }

    /** A screen shows the figures: read every 2 s until the returned function is called. */
    fun watch(): () -> Unit {
        watchers++
        if (watchers == 1 && foreground) restart()
        return {
            watchers = (watchers - 1).coerceAtLeast(0)
            if (watchers == 0) cancelPending()
        }
    }

    private fun cancelPending() {
        main.removeCallbacks(tick)
        main.removeCallbacks(compose)
        main.removeCallbacks(composeHour)
    }

    private fun restart() {
        if (!running) return
        hourAsked = 0L
        // A share from before the pause would give CPU as an average over it.
        shares.clear()
        lastCpu.clear()
        main.removeCallbacks(tick)
        main.post(tick)
    }

    /**
     * The tab list changed: which slots count (a starting or held tab's process isn't Turu's yet).
     * A slot that left is forgotten whole, so a process started again there doesn't have its CPU
     * measured from the old one's.
     */
    fun tabs(tabs: List<ShellTab>) {
        up = tabs.filter { it.down == null && it.held == null }.map { it.id }.toSet()
        starting = tabs.any { it.down != null && it.held == null }
        val keep = up + SHELL
        for (map in listOf(latest, shares, lastCpu, hours)) map.keys.retainAll(keep)
        waiting.retainAll(up)
        hourWaiting.retainAll(up)
        recomputeHour()
    }

    /** Slot [slot]'s last hour (`ShellAction.usage_hour`), oldest first, on the main thread. */
    fun hour(slot: Int, minutes: List<ProcReading>) {
        if (slot !in up) return
        hours[slot] = minutes
        hourWaiting -= slot
        if (hourWaiting.isEmpty()) {
            main.removeCallbacks(composeHour)
            composeHour()
        }
    }

    /**
     * The hour once every tab asked has answered, or after [ANSWER_TIMEOUT_MS] with what came; a
     * tab that hasn't answered keeps its hour from before, so its newest minutes are gaps.
     */
    private fun composeHour() {
        if (!running || !watched) return
        hourWaiting.clear()
        hourAt = SystemClock.elapsedRealtime()
        recomputeHour()
    }

    /** Every tab up counts in the hour, one that hasn't given its hour yet as a gap at its end. */
    private fun recomputeHour() {
        history = if (hourAt == 0L) emptyList() else lastHour(up.associateWith { hours[it].orEmpty() }, latest[SHELL]?.pss, cores, hourAt)
    }

    /** Slot [slot]'s answer (`ShellAction.usage`), on the main thread. */
    fun reading(slot: Int, pss: Long?, cpuMs: Long?) {
        if (slot !in up) return
        latest[slot] = ProcReading(pss, cpuMs, SystemClock.elapsedRealtime())
        waiting -= slot
        composeIfAllIn()
    }

    private fun composeIfAllIn() {
        if (!running || !watched) return
        if (waiting.isEmpty() && shellIn) {
            main.removeCallbacks(compose)
            compose()
        }
    }

    private fun readShell() {
        runCatching {
            reader.execute {
                val pss = runCatching { parsePss(File("/proc/self/smaps_rollup").readText()) }.getOrNull()
                val cpu = android.os.Process.getElapsedCpuTime()
                val reading = ProcReading(pss, cpu, SystemClock.elapsedRealtime())
                val info = runCatching {
                    ActivityManager.MemoryInfo().also { context.getSystemService(ActivityManager::class.java).getMemoryInfo(it) }
                }.getOrNull()
                val heat = Thermal.status() to Thermal.powerSave()
                main.post {
                    if (!running) return@post
                    latest[SHELL] = reading
                    if (info != null) phone = info
                    this.heat = heat
                    shellIn = true
                    composeIfAllIn()
                }
            }
        }
    }

    private fun compose() {
        if (!running || !watched) return
        val at = SystemClock.elapsedRealtime()
        // A process that missed this round and the one before is taken as gone.
        val readings = latest.filter { (slot, r) -> (slot == SHELL || slot in up) && at - r.at < WATCHED_MS + ANSWER_TIMEOUT_MS * 2 }
        // A tab that hasn't answered since the last look keeps its share rather than losing it.
        val (fresh, memory, _) = totals(readings, shares, cores)
        val rows = fresh.map { row -> if (row.cpu == null && readings[row.slot]?.at == shares[row.slot]?.at) row.copy(cpu = lastCpu[row.slot]) else row }
        val cpu = if (rows.isNotEmpty() && rows.all { it.cpu != null }) rows.sumOf { it.cpu!!.toDouble() }.toFloat().coerceAtMost(100f) else null
        lastCpu.clear()
        rows.forEach { r -> r.cpu?.let { lastCpu[r.slot] = it } }
        shares.clear()
        shares.putAll(readings)
        val partial = starting || rows.any { it.memory == null } || (up - readings.keys).isNotEmpty()
        val info = phone
        now = UsageNow(
            rows = rows,
            turuMemory = memory,
            partial = partial,
            turuCpu = cpu,
            phoneTotal = info?.totalMem ?: 0,
            phoneAvailable = info?.availMem ?: 0,
            tight = info != null && info.availMem < info.threshold * 2,
            cores = cores,
            thermal = heat.first,
            batterySaver = heat.second,
        )
        // The shell's own memory may have come after the tabs' hours.
        recomputeHour()
    }

    companion object {
        /** The shell's own process, among the slots. */
        const val SHELL = 0

        private const val WATCHED_MS = 2_000L

        /** How long a round waits for the tabs' answers before showing what it has. */
        private const val ANSWER_TIMEOUT_MS = 1_500L

    }
}
