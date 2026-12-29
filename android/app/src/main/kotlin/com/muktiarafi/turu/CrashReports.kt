package com.muktiarafi.turu

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.system.Os
import android.system.OsConstants
import android.util.Log
import androidx.annotation.DoNotInline
import androidx.annotation.RequiresApi
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

/**
 * How the last runs ended, from Android's own record (ActivityManager's historical exit
 * reasons, Android 11 and later): a report in the data folder's `crash/` for each exit the app
 * didn't ask for, so a crash, a hang, a low-memory
 * kill or a battery saver's kill is known after the fact without logcat. Native crashes come with
 * their tombstone (Android 12 and later), read by [Tombstone], plus the raw file next to the
 * report. The engine's memory log of that process (`crash/memory-<pid>.log`,
 * `android/src/memory.rs`) is added to its report, and the logs of older
 * processes are then deleted. The Rust side lists the reports (Diagnostics > Logs > Crashes,
 * `turu_frontend::crash_reports`) and shows a notice for new ones. Runs once per process on a
 * background thread (so startup callbacks never block Android's main thread), after
 * [CrashUploads.start]: exits Sentry doesn't catch itself go to it ([CrashUploads.exit]). Turu's
 * process tabs run it in each slot's process too, which can start at once: a file lock makes one
 * process at a time read and mark the exits, so each is reported once.
 */
object CrashReports {
    private const val TAG = "turu"

    /**
     * The most exits Android is asked for: more than Turu has processes (20 tabs' and the
     * window's), which one sweep may end together. It keeps 16 per app by default.
     */
    private const val MAX_EXITS = 32

    /** An ANR's trace can be several MB; the start has the main thread. */
    private const val MAX_TRACE_BYTES = 512 * 1024

    private const val APP_NAME = "Turu"
    private const val MEMORY_HINT = "One game client uses about 400 MB. Closing other apps while Turu runs helps."

    private val collected = AtomicBoolean(false)

    /** Floor for plausible epoch-ms timestamps (2020-01-01 UTC, before Android 11). */
    internal const val MIN_VALID_EPOCH_MS = 1_577_836_800_000L

    /** Bounded retries when a freshly-forked `:cN` slot hasn't finished writing its start stamp yet. */
    private const val START_RETRY_ATTEMPTS = 3
    private const val START_RETRY_DELAY_MS = 50L

    private fun crashDir(context: Context): File =
        File(context.getExternalFilesDir(null) ?: context.filesDir, "crash")

    private fun ensureDir(dir: File) {
        if (!dir.isDirectory && !dir.mkdirs() && !dir.isDirectory) {
            throw IOException("Couldn't make $dir")
        }
    }

    /** Android's monotonic reboot counter (API 24+), or -1 if unavailable. */
    private fun bootCount(context: Context): Int = try {
        Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, -1)
    } catch (_: Throwable) {
        -1
    }

    /**
     * Writes reports for earlier process exits since the last call. Runs on a background thread so
     * `TuruActivity.onCreate` and `SlotService.onCreate` never block Android's main thread on
     * cross-process file locks, exit-trace I/O, or `SharedPreferences.commit()` (Sentry
     * TURU-ANDROID-1A).
     *
     * When [recordSlotStart] is true (called from `SlotService.onCreate`), records this slot's
     * start timestamp (`crash/slot-<pid>.started`) on the same background thread *before* taking
     * `collect.lock` or collecting exits, avoiding both main-thread I/O and intra-process races.
     */
    fun collect(context: Context, recordSlotStart: Boolean = false) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return
        }
        if (!collected.compareAndSet(false, true)) {
            return
        }
        val appContext = context.applicationContext ?: context
        val slotPid = if (recordSlotStart) android.os.Process.myPid() else -1
        val slotStartedAt = if (recordSlotStart) System.currentTimeMillis() else -1L
        Thread(
            {
                if (recordSlotStart) {
                    try {
                        writeSlotStart(crashDir(appContext), slotPid, slotStartedAt, bootCount(appContext))
                    } catch (e: Throwable) {
                        Log.w(TAG, "Couldn't record slot start time", e)
                    }
                }
                try {
                    Api30.collectNow(appContext)
                } catch (e: Throwable) {
                    Log.w(TAG, "Couldn't read how the last runs ended", e)
                }
            },
            "Turu CrashReports",
        ).start()
    }

    private val PROCESS_LOG = Regex("""(memory|tabs)-(\d+)\.log""")
    private val SLOT_START_FILE = Regex("""(?:\.tmp-)?slot-(\d+)\.started""")
    private val INIT_ERROR_FILE = Regex("""init-error-(\d+)\.txt""")

    /**
     * Writes `slot-<pid>.started` atomically (`"<epochMs> <bootCount>\n"`, or `"<epochMs>\n"` when
     * `bootCount < 0`), overwriting any stale file from a reused PID.
     */
    internal fun writeSlotStart(dir: File, pid: Int, startedAt: Long, bootCount: Int = -1) {
        ensureDir(dir)
        val target = File(dir, "slot-$pid.started")
        val tmp = File(dir, ".tmp-slot-$pid.started")
        val content = if (bootCount >= 0) "$startedAt $bootCount\n" else "$startedAt\n"
        var renamed = false
        try {
            tmp.writeText(content)
            renamed = tmp.renameTo(target)
            if (!renamed) {
                target.writeText(content)
            }
        } finally {
            if (!renamed) {
                tmp.delete()
            }
        }
    }

    /**
     * Reads `slot-<pid>.started` (epoch ms), or null when missing, incomplete (no trailing
     * newline), below [MIN_VALID_EPOCH_MS], malformed, or from an earlier boot ([currentBootCount]).
     */
    internal fun readSlotStart(dir: File, pid: Int, currentBootCount: Int = -1): Long? {
        val file = File(dir, "slot-$pid.started")
        if (!file.isFile) return null
        return try {
            val raw = file.readText()
            if (!raw.endsWith('\n')) return null
            val parts = raw.trim().split(' ')
            if (parts.isEmpty() || parts.size > 2) return null
            val started = parts[0].toLongOrNull()?.takeIf { it >= MIN_VALID_EPOCH_MS } ?: return null
            if (parts.size == 2) {
                val fileBoot = parts[1].toIntOrNull() ?: return null
                if (currentBootCount >= 0 && fileBoot != currentBootCount) return null
            }
            started
        } catch (_: IOException) {
            null
        }
    }

    /**
     * A log file's first line. Its process rewrites the file whole on update (truncate, then
     * write), so a read can find it empty for a moment: read again a few times before giving up.
     */
    internal fun header(file: File): String {
        repeat(3) { attempt ->
            val line = file.bufferedReader().use { it.readLine() }
            if (!line.isNullOrEmpty()) return line
            if (attempt < 2) Thread.sleep(20)
        }
        return ""
    }

    /**
     * Whether running tab process `pid` started before `exitTimestamp` (epoch ms), or null if its
     * start time could not be determined unambiguously. Checks `slot-<pid>.started` (millisecond
     * precision, written by `SlotService.onCreate` with boot-count check), then `tabs-<pid>.log`
     * and `memory-<pid>.log` headers (whole-second precision, taking the earliest log timestamp so
     * a later-initialized log cannot contradict an earlier ambiguous one), then falls back to
     * [procStartedAt] (`/proc/<pid>/stat`).
     */
    internal fun startedBeforeExit(
        dir: File,
        pid: Int,
        exitTimestamp: Long,
        currentBootCount: Int = -1,
        procStartedAt: (Int) -> Long? = { null },
    ): Boolean? {
        readSlotStart(dir, pid, currentBootCount)?.let { return it < exitTimestamp }
        var earliestLogStart: Long? = null
        for (name in listOf("tabs-$pid.log", "memory-$pid.log")) {
            val file = File(dir, name)
            if (!file.isFile) continue
            val started = try {
                logStarted(header(file))
            } catch (_: IOException) {
                null
            } ?: continue
            if (started + 1_000 <= exitTimestamp) return true
            if (earliestLogStart == null || started < earliestLogStart) {
                earliestLogStart = started
            }
        }
        // Whole-second truncation means trueStart >= earliestLogStart; only if every log is at or
        // after exitTimestamp is the start unambiguously not before the exit.
        if (earliestLogStart != null && earliestLogStart >= exitTimestamp) return false
        procStartedAt(pid)?.let { return it < exitTimestamp }
        return null
    }

    /**
     * Resolves [startedBeforeExit] for all running tab processes, retrying briefly as a batch if
     * any freshly-forked slot hasn't finished writing its `slot-<pid>.started` stamp yet.
     */
    internal fun resolveTabProcesses(
        runningTabs: List<Pair<String, Int>>,
        dir: File,
        exitTimestamp: Long,
        currentBootCount: Int = -1,
        procStartedAt: (Int) -> Long? = { null },
        retryAttempts: Int = START_RETRY_ATTEMPTS,
        sleepMs: (Long) -> Unit = { Thread.sleep(it) },
    ): List<TabProcess> {
        val resolved = runningTabs.map { (slot, pid) ->
            pid to TabProcess(slot, startedBeforeExit(dir, pid, exitTimestamp, currentBootCount, procStartedAt))
        }.toMutableList()
        var attempt = 1
        while (attempt < retryAttempts && resolved.any { it.second.startedBeforeExit == null }) {
            sleepMs(START_RETRY_DELAY_MS)
            for (i in resolved.indices) {
                val (pid, current) = resolved[i]
                if (current.startedBeforeExit == null) {
                    val updated = startedBeforeExit(dir, pid, exitTimestamp, currentBootCount, procStartedAt)
                    if (updated != null) {
                        resolved[i] = pid to current.copy(startedBeforeExit = updated)
                    }
                }
            }
            attempt++
        }
        // By number: c2 before c10.
        return resolved.map { it.second }.sortedWith(compareBy({ it.slot.length }, { it.slot }))
    }

    /**
     * The tabs' processes that played on after the window's exit, by their `memory-<pid>.log` and
     * `tabs-<pid>.log` files (the window's process writes neither): started before the exit and
     * updated more than a minute after it. Deduplicated per PID (keeping the latest modification
     * time). Not through Android's list of running processes, so a tab that played on and ended
     * before the exits were read still counts, as long as its log is kept (until a collection
     * after its own exit).
     */
    internal fun tabLogsAcross(dir: File, exitPid: Int, exitTimestamp: Long): List<TabLog> {
        val byPid = mutableMapOf<Int, Long>()
        for (file in dir.listFiles().orEmpty()) {
            val match = PROCESS_LOG.matchEntire(file.name) ?: continue
            val pid = match.groupValues[2].toIntOrNull() ?: continue
            if (pid == exitPid) continue
            // Each file on its own: one unreadable log doesn't hide the others.
            try {
                val started = logStarted(header(file))
                val lastReading = file.lastModified()
                if (started != null && playedOn(started, lastReading, exitTimestamp)) {
                    val prev = byPid[pid]
                    if (prev == null || lastReading > prev) {
                        byPid[pid] = lastReading
                    }
                }
            } catch (e: IOException) {
                Log.w(TAG, "Couldn't read ${file.name}", e)
            }
        }
        return byPid.entries.sortedBy { it.key }.map { (pid, lastReading) -> TabLog(pid, lastReading) }
    }

    /**
     * Deletes `memory-<pid>.log`, `tabs-<pid>.log`, and `slot-<pid>.started` (plus `.tmp-` files)
     * belonging to processes not in [runningPids].
     */
    internal fun deleteStaleProcessFiles(dir: File, runningPids: Set<Int>) {
        dir.listFiles { file ->
            val pid = PROCESS_LOG.matchEntire(file.name)?.groupValues?.get(2)?.toIntOrNull()
                ?: SLOT_START_FILE.matchEntire(file.name)?.groupValues?.get(1)?.toIntOrNull()
                ?: INIT_ERROR_FILE.matchEntire(file.name)?.groupValues?.get(1)?.toIntOrNull()
            pid != null && pid !in runningPids
        }?.forEach { it.delete() }
    }

    /**
     * The tabs open at the end and the most this run, from the tabs log's last line
     * ("12:00:00 2 tabs, at most 3 this run: ...").
     */
    internal fun tabCounts(log: String): Pair<Int, Int>? {
        val line = log.lineSequence().lastOrNull { TAB_COUNTS.containsMatchIn(it) } ?: return null
        val match = TAB_COUNTS.find(line) ?: return null
        return match.groupValues[1].toInt() to match.groupValues[2].toInt()
    }

    private val TAB_COUNTS = Regex("""(\d+) tabs?, at most (\d+)""")

    /** The exit status of a Turu slot that lost its GPU (`android/src/memory.rs`). */
    private const val EXIT_GPU_LOST = 86

    /** The exit status of a Turu slot started again by hand (`android/src/memory_kills.rs`). */
    private const val EXIT_START_AGAIN = 87

    /** The exit status of a Turu slot that failed fatally during init (`android/src/lib.rs`). */
    internal const val EXIT_INIT_FAILED = 88

    /**
     * The exit status of a Turu slot that started no engine (`SlotService.onDestroy`): Android didn't
     * let it start in the background, or it had failed or been killed too often ([restartMayStartEngine]).
     */
    internal const val EXIT_NOT_STARTED = 89

    /** [EXIT_INIT_FAILED], where the failure couldn't be counted in the data folder (a full disk, say). */
    internal const val EXIT_INIT_UNCOUNTED = 90

    private fun initFailed(status: Int) = status == EXIT_INIT_FAILED || status == EXIT_INIT_UNCOUNTED

    /** What an unexpected exit ended. */
    enum class ExitKind {
        /** A process with something running: a tab playing, the window on screen. */
        RUNNING,

        /** The window's process alone, its tabs' went on ([windowEndedAlone]). */
        WINDOW_ALONE,

        /** A process cached in the background with nothing running in it ([idle]). */
        IDLE,
    }

    /** How a process ended: Android's `ApplicationExitInfo` timestamp (ms), reason and status. */
    data class ProcessExit(val timestamp: Long, val reason: Int, val status: Int)

    /**
     * How process `processName` of this app last ended, from Android's record (Android 11 and
     * later; null before, or with no record): Turu's process tabs read it as a slot starts, to tell
     * a kill for memory from other restarts. Its own query, over every record Android keeps (the
     * other processes' exits may be newer): [collect] may have marked this one read already.
     */
    fun lastExit(context: Context, processName: String): ProcessExit? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
        return Api30.lastExit(context, processName)
    }

    /**
     * The newest of a process's exits, but for those of a slot Android started again that ran no
     * engine ([EXIT_NOT_STARTED]): they would hide the crash or the kill it was started again for.
     */
    internal fun lastRealExit(exits: List<ProcessExit>): ProcessExit? = exits
        .filterNot { it.reason == ApplicationExitInfo.REASON_EXIT_SELF && it.status == EXIT_NOT_STARTED }
        .maxByOrNull { it.timestamp }

    /**
     * The slot processes the shell killed ([noteKilledByShell]), a line each: PID and time (ms).
     * `crash_reports.rs` has the name too, so as not to show it as a report.
     */
    private const val KILLED_BY_SHELL = "killed-by-shell.txt"
    private const val SIGKILL = 9

    /**
     * The shell is about to kill process [pid], a tab's that hangs (Try again, [SlotShell]). Android
     * records that like a kill of its own; it's neither reported nor counted as one for memory.
     */
    fun noteKilledByShell(context: Context, pid: Int) {
        try {
            val dir = crashDir(context)
            ensureDir(dir)
            val file = File(dir, KILLED_BY_SHELL)
            val lines = (if (file.isFile) file.readLines() else emptyList()) + "$pid ${System.currentTimeMillis()}"
            // Replaced whole: a slot starting now may be reading it.
            val new = File(dir, "$KILLED_BY_SHELL.tmp")
            new.writeText(lines.takeLast(20).joinToString("\n", postfix = "\n"))
            if (!new.renameTo(file)) Log.w(TAG, "Couldn't note the kill of process $pid")
        } catch (e: Exception) {
            Log.w(TAG, "Couldn't note the kill of process $pid", e)
        }
    }

    /** Whether [notes] ([KILLED_BY_SHELL]) say that the shell ended process [pid], gone at [timestamp] (ms). */
    internal fun killedByShell(notes: List<String>, pid: Int, reason: Int, status: Int, timestamp: Long): Boolean =
        reason == ApplicationExitInfo.REASON_SIGNALED && status == SIGKILL && notes.any { line ->
            val (noted, at) = line.split(' ').mapNotNull { it.toLongOrNull() }.takeIf { it.size == 2 } ?: return@any false
            // Another process can get its PID later.
            noted == pid.toLong() && timestamp - at in -1_000L..30_000L
        }

    /**
     * Whether this process, slot [slot]'s, runs without an engine ([SlotService.startedEngine]). A
     * frozen shell can keep it bound, and Android makes it again after each kill: those are neither
     * reported nor taken for how the tab ended ([lastExit]). In the slot's `no-engine-c<N>.log`,
     * which only its own process writes: PID and time (ms), a line each.
     */
    fun noteEngine(context: Context, slot: Int, started: Boolean) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        try {
            val dir = crashDir(context)
            ensureDir(dir)
            noteEngine(noEngineFile(dir, slot), android.os.Process.myPid(), started, System.currentTimeMillis())
        } catch (e: IOException) {
            Log.w(TAG, "Couldn't note whether the slot has an engine", e)
        }
    }

    internal fun noteEngine(file: File, pid: Int, started: Boolean, now: Long) {
        val before = if (file.isFile) file.readLines() else emptyList()
        // An earlier process may have had this PID.
        val others = before.filterNot { it.startsWith("$pid ") }
        val lines = if (started) others else others + "$pid $now"
        if (lines == before) return
        // Replaced whole: another process may be reading it.
        val new = File(file.path + ".tmp")
        new.writeText(lines.takeLast(20).joinToString("") { "$it\n" })
        if (!new.renameTo(file)) throw IOException("Couldn't replace ${file.name}")
    }

    private fun noEngineFile(dir: File, slot: Int) = File(dir, "no-engine-c$slot.log")

    /**
     * Whether [processName]'s process [pid], gone at [timestamp] (ms), was killed (not a crash)
     * while it ran no engine ([noteEngine]): nothing was lost.
     */
    internal fun killedWithoutEngine(
        dir: File,
        processName: String,
        pid: Int,
        reason: Int,
        status: Int,
        timestamp: Long,
    ): Boolean {
        val killed = (reason in IDLE_REASONS || reason == ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE) &&
            !(reason == ApplicationExitInfo.REASON_SIGNALED && isNativeCrashSignal(status))
        // The window's process has no slot.
        val slot = processName.substringAfterLast(":c", "").toIntOrNull()
        if (!killed || slot == null) return false
        val notes = runCatching { noEngineFile(dir, slot).readLines() }.getOrDefault(emptyList())
        return notes.any { line ->
            val (noted, at) = line.split(' ').mapNotNull { it.toLongOrNull() }.takeIf { it.size == 2 } ?: return@any false
            noted == pid.toLong() && timestamp >= at - 1_000L
        }
    }

    private fun killNotes(context: Context): List<String> =
        runCatching { File(crashDir(context), KILLED_BY_SHELL).readLines() }.getOrDefault(emptyList())

    /** What says whether the window's tabs outlived it: their running processes and their logs. */
    internal data class WindowTabs(val processes: List<TabProcess>, val logs: List<TabLog>) {
        /** A log played on, or a process running now started before the exit or at a time unread. */
        fun mayHavePlayedOn(): Boolean = logs.isNotEmpty() || processes.any { it.startedBeforeExit != false }
    }

    /** A tab's process whose log (`memory-<pid>.log` or `tabs-<pid>.log`) ran across the exit: its pid and last update (ms). */
    internal data class TabLog(val pid: Int, val lastReading: Long)

    /** When a process log's process started, from its header ("..., started 2026-11-30 13:26:47 +0700"). */
    internal fun logStarted(header: String): Long? {
        val text = LOG_STARTED.find(header)?.groupValues?.get(1) ?: return null
        return try {
            SimpleDateFormat("yyyy-MM-dd HH:mm:ss Z", Locale.US).parse(text)?.time
        } catch (_: java.text.ParseException) {
            null
        }
    }

    private val LOG_STARTED = Regex("""started (\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} [+-]\d{4})""")

    /**
     * Whether a process that started at `started` and last wrote at `lastReading` played on past
     * `exitAt`: a reading over a minute after it (one a minute), not one Android's same sweep cut.
     * The header's start is whole seconds (`memory.rs`): a process started later in the exit's
     * second reads as before it, so the start must be a full second before.
     */
    internal fun playedOn(started: Long, lastReading: Long, exitAt: Long): Boolean =
        started + 1_000 <= exitAt && lastReading > exitAt + 60_000

    /** The report's line of the tabs' logs: "pid 20630 (last reading 2026-11-30 22:24:15)". */
    internal fun describeTabLogs(logs: List<TabLog>): String =
        if (logs.isEmpty()) {
            "none"
        } else {
            val time = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US)
            logs.joinToString(", ") { "pid ${it.pid} (last reading ${time.format(Date(it.lastReading))})" }
        }

    /**
     * A tab's process running as the exits are read: its slot (`c1`), and whether it started
     * before the exit (null: its start couldn't be read).
     */
    internal data class TabProcess(val slot: String, val startedBeforeExit: Boolean?)

    /** The report's line of the tabs' processes: "c1 (started before it), c2 (start unreadable)". */
    internal fun describeTabProcesses(processes: List<TabProcess>): String =
        if (processes.isEmpty()) {
            "none"
        } else {
            processes.joinToString(", ") { process ->
                process.slot + when (process.startedBeforeExit) {
                    true -> " (started before it)"
                    false -> " (started after it)"
                    null -> " (start unreadable)"
                }
            }
        }

    /** Sentry's tag of the tabs' processes, by count: "none", "2 before", "1 before, 1 unreadable". */
    internal fun tabProcessesTag(processes: List<TabProcess>): String {
        if (processes.isEmpty()) return "none"
        return listOf(true to "before", false to "after", null to "unreadable")
            .mapNotNull { (started, label) ->
                val count = processes.count { it.startedBeforeExit == started }
                if (count > 0) "$count $label" else null
            }
            .joinToString(", ")
    }

    /**
     * POSIX signals on Linux/Android that indicate an in-process native crash or abort rather than
     * an external kill from the OS or a battery saver: `SIGILL` (4), `SIGTRAP` (5), `SIGABRT` (6),
     * `SIGBUS` (7), `SIGFPE` (8), `SIGSEGV` (11), and `SIGSYS` (31, seccomp-bpf).
     */
    private val NATIVE_CRASH_SIGNALS = setOf(4, 5, 6, 7, 8, 11, 31)

    internal fun isNativeCrashSignal(status: Int): Boolean = status in NATIVE_CRASH_SIGNALS

    /**
     * Whether nothing ran in the process when Android closed it: a phone's cleaner or Android's own
     * reclaim ("empty #9", low memory) of a process cached in the background, with no tab open in
     * it and, for the window's, no tab's process that may have outlived it ([WindowTabs]). A
     * process playing has its foreground service, the window on screen is foreground: neither is
     * cached. Not a CPU kill: something used the CPU. Not a native abort/crash signal reported via
     * `REASON_SIGNALED` (e.g. `SIGABRT` from `pthread_key_t` exhaustion, TURU-ANDROID-1N). Such an
     * exit gets no notice and its own issue in Sentry (tag `idle`); TURU-ANDROID-A and -F had them
     * as kills of a running Turu.
     */
    internal fun idle(
        reason: Int,
        importance: Int,
        tabsOpen: Int?,
        windowTabs: WindowTabs?,
        status: Int = 0,
    ): Boolean =
        reason in IDLE_REASONS &&
            !(reason == ApplicationExitInfo.REASON_SIGNALED && isNativeCrashSignal(status)) &&
            importance >= ActivityManager.RunningAppProcessInfo.IMPORTANCE_CACHED &&
            importance < ActivityManager.RunningAppProcessInfo.IMPORTANCE_GONE &&
            (tabsOpen ?: 0) == 0 &&
            (windowTabs == null || !windowTabs.mayHavePlayedOn())

    /**
     * Whether Turu's window alone was closed: the activity's process (process tabs' shell) ended
     * by a kill, not a crash or native abort signal, while a tab's process that started before it
     * still runs. Android closes the shell, which has no foreground service, on its own in the
     * background (2% of a core at most, TURU-ANDROID-D), and the tabs play on.
     */
    internal fun windowEndedAlone(reason: Int, status: Int, tabs: WindowTabs): Boolean {
        when (reason) {
            ApplicationExitInfo.REASON_CRASH,
            ApplicationExitInfo.REASON_CRASH_NATIVE,
            ApplicationExitInfo.REASON_ANR,
            ApplicationExitInfo.REASON_EXIT_SELF,
            ApplicationExitInfo.REASON_INITIALIZATION_FAILURE,
            -> return false
            ApplicationExitInfo.REASON_SIGNALED ->
                if (isNativeCrashSignal(status)) return false
        }
        return tabs.processes.any { it.startedBeforeExit == true } || tabs.logs.isNotEmpty()
    }

    /**
     * How Android describes ending the app because its "Install unknown apps" switch was changed
     * (`REASON_OTHER`), which Turu asks for to update itself.
     */
    private const val INSTALL_SWITCH_CHANGED = "REQUEST_INSTALL_PACKAGES changed"

    /** Not a stop someone asked for (Force stop, an update, a permission switched, the app's own clean exit). */
    internal fun isUnexpectedExit(reason: Int, status: Int, description: String? = null): Boolean = when (reason) {
        ApplicationExitInfo.REASON_OTHER -> description?.startsWith(INSTALL_SWITCH_CHANGED) != true
        ApplicationExitInfo.REASON_USER_REQUESTED,
        ApplicationExitInfo.REASON_USER_STOPPED,
        ApplicationExitInfo.REASON_PACKAGE_UPDATED,
        ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE,
        -> false
        // A slot that lost its GPU ends itself to start again (`memory.rs`, `EXIT_GPU_LOST`): that
        // went to Sentry as a warning already.
        // Nor one started again by hand after kills for memory (`memory_kills.rs`, `EXIT_START_AGAIN`),
        // nor one that never started (`EXIT_NOT_STARTED`).
        ApplicationExitInfo.REASON_EXIT_SELF ->
            status != 0 && status != EXIT_GPU_LOST && status != EXIT_START_AGAIN && status != EXIT_NOT_STARTED
        else -> true
    }

    internal fun summaryFor(
        reason: Int,
        status: Int,
        description: String?,
        kind: ExitKind = ExitKind.RUNNING,
        appName: String = APP_NAME,
    ): String {
        val detail = if (!description.isNullOrEmpty()) " ($description)" else ""
        val turu = if (kind == ExitKind.WINDOW_ALONE) "$appName's window" else appName
        if (kind == ExitKind.IDLE) {
            val why = if (reason == ApplicationExitInfo.REASON_LOW_MEMORY) " (low memory)" else detail
            return "Android cleared $turu from the background while nothing ran in it$why"
        }
        return when (reason) {
            ApplicationExitInfo.REASON_LOW_MEMORY -> "Android closed $turu to free memory: the phone ran low"
            ApplicationExitInfo.REASON_CRASH_NATIVE ->
                if (status == 6) {
                    "$turu crashed: native code aborted (signal 6)"
                } else {
                    "$turu crashed in native code (signal $status)"
                }
            ApplicationExitInfo.REASON_CRASH -> "$turu crashed: a Java exception$detail"
            ApplicationExitInfo.REASON_ANR -> "$turu stopped responding and Android closed it"
            ApplicationExitInfo.REASON_SIGNALED ->
                when {
                    status == 6 -> "$turu crashed: native code aborted (signal 6)$detail"
                    isNativeCrashSignal(status) -> "$turu crashed in native code (signal $status)$detail"
                    else -> "The system killed $turu (signal $status)$detail"
                }
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE ->
                "Android closed $turu for using too much CPU in the background$detail"
            ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> "$turu failed to start$detail"
            ApplicationExitInfo.REASON_PERMISSION_CHANGE -> "Android closed $turu after a permission changed"
            ApplicationExitInfo.REASON_DEPENDENCY_DIED -> "Android closed $turu after a process it depends on died"
            ApplicationExitInfo.REASON_FREEZER -> "Android closed $turu while it was frozen in the background"
            ApplicationExitInfo.REASON_EXIT_SELF ->
                if (initFailed(status)) {
                    if (!description.isNullOrEmpty()) {
                        "$turu failed to start: $description (exit $status)"
                    } else {
                        "$turu failed to start (exit $status)"
                    }
                } else {
                    "$turu exited with status $status"
                }
            else -> "The system closed $turu$detail"
        }
    }

    private val IDLE_REASONS = setOf(
        ApplicationExitInfo.REASON_LOW_MEMORY,
        ApplicationExitInfo.REASON_OTHER,
        ApplicationExitInfo.REASON_SIGNALED,
        ApplicationExitInfo.REASON_FREEZER,
        ApplicationExitInfo.REASON_UNKNOWN,
    )

    /**
     * A report's file name, without `.txt`: "exit-2026-12-01_06-58-59-signaled", and for a tab's
     * process its slot ("...-signaled-c3"). Without the slot, tabs killed in the same second (one
     * sweep of Android's, or Quit Turu) wrote one file, and the last overwrote the others'.
     */
    internal fun reportName(time: String, reason: String, processName: String?): String {
        val slot = processName?.substringAfter(':', "")?.takeIf { it.isNotEmpty() }
        return "exit-$time-${reason.lowercase(Locale.US)}" + (slot?.let { "-$it" } ?: "")
    }

    internal fun hintFor(
        reason: Int,
        appName: String,
        memoryHint: String,
        manufacturer: String? = Build.MANUFACTURER,
        brand: String? = Build.BRAND,
        status: Int = 0,
    ): String? {
        if (reason == ApplicationExitInfo.REASON_SIGNALED && isNativeCrashSignal(status)) {
            return null
        }
        return when (reason) {
            ApplicationExitInfo.REASON_LOW_MEMORY -> memoryHint.takeIf { it.isNotEmpty() }
            ApplicationExitInfo.REASON_SIGNALED,
            ApplicationExitInfo.REASON_OTHER,
            ApplicationExitInfo.REASON_UNKNOWN,
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
            ApplicationExitInfo.REASON_FREEZER,
            ->
                if (transsion(manufacturer, brand)) {
                    "If nobody stopped $appName: HiOS, XOS and itel OS (Infinix, TECNO, itel) close or pause apps in " +
                        "the background on their own, even with battery optimisation off. Open Phone Master (or " +
                        "Settings > Battery / Power Marathon) and allow Auto-start and background running for $appName, " +
                        "then lock $appName in recent apps."
                } else if (colorOs(manufacturer, brand)) {
                    // EXCESSIVE_RESOURCE_USAGE "o-kill:6" on an OPPO A9 2020 running as a foreground
                    // service: ColorOS's own background manager (Android's CPU check spares those).
                    "If nobody stopped $appName: ColorOS (OPPO, realme, OnePlus) closes apps in the background on " +
                        "its own, even with battery optimisation off. In Settings > Battery > App battery " +
                        "management > $appName, allow background activity and auto launch; also lock $appName in the " +
                        "recent apps (hold its card, then the lock)."
                } else {
                    "If nobody stopped $appName: some phones' battery savers (Xiaomi's MIUI and HyperOS, Huawei, " +
                        "Samsung's sleeping apps, ColorOS on OPPO, realme and OnePlus, HiOS/XOS/itel OS on Infinix, " +
                        "TECNO and itel) close apps in the background. Allow $appName to start on its own (Autostart) " +
                        "and set its battery saver to No restrictions."
                }
            else -> null
        }
    }

    /**
     * Transsion phones (Infinix's XOS, TECNO's HiOS and itel's itel OS): on MediaTek models
     * `Build.BRAND` is `"itel"`, `"Infinix"` or `"TECNO"`, while `Build.MANUFACTURER` is often
     * `"ITEL MOBILE LIMITED"`, `"INFINIX MOBILITY LIMITED"`, `"TECNO MOBILE LIMITED"` or
     * `"TRANSSION"`.
     */
    fun transsion(manufacturer: String? = Build.MANUFACTURER, brand: String? = Build.BRAND): Boolean =
        listOfNotNull(manufacturer, brand).any { raw ->
            val normalized = raw.trim().lowercase(Locale.US)
            normalized in TRANSSION_EXACT || TRANSSION_PREFIXES.any { normalized.startsWith(it) }
        }

    private val TRANSSION_EXACT = setOf("itel", "infinix", "tecno", "transsion")
    private val TRANSSION_PREFIXES = listOf("itel ", "infinix ", "tecno ")

    /** OPPO, realme and OnePlus phones run ColorOS (OnePlus since Android 12's OxygenOS 12). */
    fun colorOs(manufacturer: String? = Build.MANUFACTURER, brand: String? = Build.BRAND): Boolean =
        listOfNotNull(manufacturer, brand).any { raw ->
            raw.trim().lowercase(Locale.US) in COLOR_OS_BRANDS
        }

    private val COLOR_OS_BRANDS = setOf("oppo", "realme", "oneplus")

    @RequiresApi(Build.VERSION_CODES.R)
    private object Api30 {
        @DoNotInline
        fun collectNow(context: Context) {
            val dir = crashDir(context)
            ensureDir(dir)
            // The app's other processes (process tabs' slots) may be collecting at the same moment.
            RandomAccessFile(File(dir, "collect.lock"), "rw").use { file ->
                file.channel.lock().use { collectLocked(context, dir) }
            }
        }

        private fun collectLocked(context: Context, dir: File) {
            val prefs = context.getSharedPreferences("crash", Context.MODE_PRIVATE)
            val last = prefs.getLong("lastExit", 0)
            val activities = context.getSystemService(ActivityManager::class.java)
            val exits = activities.getHistoricalProcessExitReasons(context.packageName, 0, MAX_EXITS)
            val killNotes = killNotes(context)
            var newest = last
            // Newest first; the reports' times sort them anyway.
            for (exit in exits) {
                if (exit.timestamp <= last) {
                    continue
                }
                newest = maxOf(newest, exit.timestamp)
                if (!unexpected(exit) ||
                    killedByShell(killNotes, exit.pid, exit.reason, exit.status, exit.timestamp) ||
                    killedWithoutEngine(dir, exit.processName, exit.pid, exit.reason, exit.status, exit.timestamp)
                ) {
                    continue
                }
                try {
                    write(context, activities, dir, exit)
                } catch (e: Throwable) {
                    Log.w(TAG, "Couldn't write the report of an exit", e)
                }
            }
            // Written before the lock is let go (not `apply`, which writes later), for the next process.
            prefs.edit().putLong("lastExit", newest).commit()
            deleteMemoryLogs(dir, activities)
        }

        @DoNotInline
        fun lastExit(context: Context, processName: String): ProcessExit? = try {
            val killNotes = killNotes(context)
            val dir = crashDir(context)
            context.getSystemService(ActivityManager::class.java)
                .getHistoricalProcessExitReasons(context.packageName, 0, 0)
                .filter { it.processName == processName }
                .filterNot { killedByShell(killNotes, it.pid, it.reason, it.status, it.timestamp) }
                .filterNot { killedWithoutEngine(dir, processName, it.pid, it.reason, it.status, it.timestamp) }
                .map { ProcessExit(it.timestamp, it.reason, it.status) }
                .let(::lastRealExit)
        } catch (e: Throwable) {
            Log.w(TAG, "Couldn't read how $processName last ended", e)
            null
        }

        /**
         * The memory logs, tabs logs, and slot start stamps of earlier processes, once their
         * reports have them (or they ended well). Not those of the app's processes still running
         * (other process tabs). Skips cleanup if `runningAppProcesses` returns null, so live
         * one-shot `slot-<pid>.started` stamps are never wiped.
         */
        private fun deleteMemoryLogs(dir: File, activities: ActivityManager) {
            val processes = activities.runningAppProcesses ?: return
            val running = processes.map { it.pid }.toSet() + android.os.Process.myPid()
            deleteStaleProcessFiles(dir, running)
        }

        /** Not a stop someone asked for (Force stop, an update, the app's own clean exit). */
        private fun unexpected(exit: ApplicationExitInfo): Boolean =
            isUnexpectedExit(exit.reason, exit.status, exit.description)

        private fun write(context: Context, activities: ActivityManager, dir: File, exit: ApplicationExitInfo) {
            ensureDir(dir)
            val reason = exit.reason
            val `when` = exit.timestamp
            val time = SimpleDateFormat("yyyy-MM-dd_HH-mm-ss", Locale.US).format(Date(`when`))
            var name = reportName(time, reasonName(reason), exit.processName)
            // Two exits of one slot can't share a second; the pid keeps them apart anyway.
            if (File(dir, "$name.txt").exists()) name += "-${exit.pid}"
            val trace = readTrace(exit)
            val tombstone = trace != null && reason == ApplicationExitInfo.REASON_CRASH_NATIVE
            // How many game clients the process held (turu_frontend's tabs_log): Sentry can then tell
            // one account's low-memory kills from several (docs/TAB_PROCESSES_PROPOSAL.md, M0).
            val tabsLog = File(dir, "tabs-${exit.pid}.log")
            val tabsText = if (tabsLog.isFile) tabsLog.readText() else null
            val tabs = tabsText?.let(::tabCounts)
            // The window's process: whether its tabs' processes outlived it, from those running now
            // and from their logs.
            val window = exit.processName == context.packageName
            val windowTabs = if (window) {
                WindowTabs(tabProcesses(context, activities, dir, exit), tabLogsAcross(dir, exit.pid, exit.timestamp))
            } else {
                null
            }
            val windowAlone = windowTabs != null && windowEndedAlone(exit.reason, exit.status, windowTabs)
            val idle = !windowAlone && idle(exit.reason, exit.importance, tabs?.first, windowTabs, exit.status)
            val kind = when {
                windowAlone -> ExitKind.WINDOW_ALONE
                idle -> ExitKind.IDLE
                else -> ExitKind.RUNNING
            }
            val initErrorFile = if (reason == ApplicationExitInfo.REASON_EXIT_SELF && initFailed(exit.status)) {
                File(dir, "init-error-${exit.pid}.txt").takeIf { it.isFile }
            } else {
                null
            }
            val initErrorText = initErrorFile?.runCatching { readText().trim() }?.getOrNull()?.takeIf { it.isNotEmpty() }
            val summary = summary(exit, kind, initErrorText?.lineSequence()?.firstOrNull()?.take(200))
            val report = StringBuilder()
            report.append(summary).append("\n\n")
            when (kind) {
                ExitKind.WINDOW_ALONE -> windowHint()
                ExitKind.IDLE -> idleHint()
                ExitKind.RUNNING -> hint(exit)
            }?.let { report.append(it).append("\n\n") }
            report.append("When: ").append(SimpleDateFormat("yyyy-MM-dd HH:mm:ss Z", Locale.US).format(Date(`when`)))
                .append('\n')
            report.append("Reason: ").append(reasonName(reason)).append(" (").append(reason)
                .append("), status ").append(exit.status).append('\n')
            exit.description?.let { report.append("Description: ").append(it).append('\n') }
            report.append("Was: ").append(importance(exit.importance)).append('\n')
            // Android often leaves RSS and PSS at 0 (ColorOS's kills: "RSS 0 MB"), and some phones
            // fill in nonsense (an OPPO: 20 million MB): only sizes the phone's memory could hold are
            // shown, and the line is left out without any (Turu's memory log below has the readings).
            val phoneMemory = ActivityManager.MemoryInfo().also { activities.getMemoryInfo(it) }.totalMem
            val sizes = listOf("RSS" to exit.rss, "PSS" to exit.pss)
                .filter { (_, kb) -> kb > 0 && kb * 1024 <= phoneMemory }
                .joinToString(", ") { (name, kb) -> "$name ${kb / 1024} MB" }
            if (sizes.isNotEmpty()) {
                report.append("Memory at the end: ").append(sizes).append('\n')
            }
            if (tabs != null) {
                report.append("Tabs at the end: ").append(tabs.first).append(" (at most ").append(tabs.second)
                    .append(" this run)\n")
            }
            if (windowTabs != null) {
                // Not below 0 if the clock went back since.
                val minutes = ((System.currentTimeMillis() - `when`) / 60_000).coerceAtLeast(0)
                report.append("Read: ").append(minutes).append(" min after the exit\n")
                report.append("Tab processes now: ").append(describeTabProcesses(windowTabs.processes)).append('\n')
                report.append("Tab logs across the exit: ").append(describeTabLogs(windowTabs.logs)).append('\n')
            }
            appendDevice(context, activities, report)
            if (initErrorText != null) {
                report.append("\nStartup failure\n").append(initErrorText).append('\n')
            }
            if (tabsText != null) {
                report.append("\nTabs over the run (").append(tabsLog.name).append(", a line per change)\n")
                    .append(tabsText)
            }
            val memory = File(dir, "memory-${exit.pid}.log")
            if (memory.isFile) {
                report.append("\nMemory over the run (").append(memory.name).append(", a reading a minute)\n")
                    .append(memory.readText())
            }
            if (tombstone) {
                val formatted = Tombstone.format(trace)
                val raw = File(dir, "$name-tombstone.pb")
                raw.writeBytes(trace)
                report.append("\nTombstone (raw: ").append(raw.name).append(")\n")
                report.append(formatted ?: "Couldn't read it; the raw file has it.\n")
            } else if (trace != null) {
                report.append("\nTrace\n").append(String(trace, Charsets.UTF_8))
                if (trace.size >= MAX_TRACE_BYTES) {
                    report.append("\n... (cut)\n")
                }
            }
            val file = File(dir, "$name.txt")
            // Write to a hidden temp file (ignored by `list_in`) and mark silent exits seen before
            // publishing via atomic rename, so concurrent `take_unseen_in()` scans never read a
            // partial summary or flash a notice for a WINDOW_ALONE/IDLE report.
            val tmp = File(dir, ".tmp-$name.txt")
            tmp.writeText(report.toString())
            // The list sorts by this: the exit's time, not the report's.
            tmp.setLastModified(`when`)
            // Nothing to tell the person about when the tabs played on, or nothing ran: listed,
            // without the notice (`turu_frontend::crash_reports`' seen list).
            if (kind != ExitKind.RUNNING) markSeen(dir, file.name)
            if (!tmp.renameTo(file)) {
                file.writeText(report.toString())
                file.setLastModified(`when`)
                tmp.delete()
            }
            // Sentry reports crashes and ANRs itself (with more detail); the rest goes from here.
            if (reason != ApplicationExitInfo.REASON_CRASH && reason != ApplicationExitInfo.REASON_CRASH_NATIVE &&
                reason != ApplicationExitInfo.REASON_ANR
            ) {
                CrashUploads.exit(
                    reasonName(reason),
                    summary,
                    file,
                    tabs,
                    exit.processName,
                    kind,
                    windowTabs?.let { tabProcessesTag(it.processes) },
                    windowTabs?.logs?.size,
                    signal = exit.status.takeIf { reason == ApplicationExitInfo.REASON_SIGNALED },
                )
            }
            Log.w(TAG, "The last run ended: $summary ($file)")
        }

        /**
         * The tabs' processes running now (process tabs, `:c1` ... `:c20`), against `exit`'s time. In
         * every window exit's report and in Sentry (tag `tab_processes`): on 0.4.0-beta.4 no window
         * exit was found alone, ~95 of them, and this with [tabLogsAcross] tells "no tab ran" from
         * "the check missed it".
         */
        private fun tabProcesses(
            context: Context,
            activities: ActivityManager,
            dir: File,
            exit: ApplicationExitInfo,
        ): List<TabProcess> {
            val tab = "${context.packageName}:c"
            val currentBoot = bootCount(context)
            return try {
                val runningTabs = activities.runningAppProcesses.orEmpty()
                    .filter { it.processName.startsWith(tab) }
                    .map { it.processName.substringAfter(':') to it.pid }
                resolveTabProcesses(runningTabs, dir, exit.timestamp, currentBoot, ::startedAt)
            } catch (e: Exception) {
                Log.w(TAG, "Couldn't list the tabs' processes", e)
                emptyList()
            }
        }

        /** When process `pid` started (ms since the epoch), from `/proc/<pid>/stat`; null if unreadable. */
        private fun startedAt(pid: Int): Long? = try {
            val stat = File("/proc/$pid/stat").readText()
            // After the name in parentheses: field 3 on; the start time is field 22, in clock ticks since boot.
            val ticks = stat.substringAfterLast(')').trim().split(' ')[19].toLong()
            val hz = Os.sysconf(OsConstants._SC_CLK_TCK).coerceAtLeast(1L)
            val boot = System.currentTimeMillis() - SystemClock.elapsedRealtime()
            boot + ticks * 1000 / hz
        } catch (_: Exception) {
            null
        }

        /** Adds report `name` to the list of those a notice was shown for. */
        private fun markSeen(dir: File, name: String) {
            try {
                File(dir, ".seen").appendText("\n$name\n")
            } catch (e: IOException) {
                Log.w(TAG, "Couldn't mark $name seen", e)
            }
        }

        /** The report's hint when only the window was closed ([windowEndedAlone]). */
        private fun windowHint(): String =
            "$APP_NAME's tabs kept running: Android closed only its window in the background, which opens again " +
                "when you come back. Nothing was lost."

        /** The report's hint when nothing ran in the process ([idle]). */
        private fun idleHint(): String =
            "Nothing was running in $APP_NAME: Android clears apps left in the background when it needs " +
                "the memory, or a cleaner did. Nothing was lost."

        private fun summary(
            exit: ApplicationExitInfo,
            kind: ExitKind = ExitKind.RUNNING,
            detailOverride: String? = null,
        ): String = summaryFor(exit.reason, exit.status, detailOverride ?: exit.description, kind, APP_NAME)

        /** What the person can do about it, when there is something. */
        private fun hint(exit: ApplicationExitInfo): String? =
            hintFor(exit.reason, APP_NAME, MEMORY_HINT, status = exit.status)

        private fun appendDevice(context: Context, activities: ActivityManager, report: StringBuilder) {
            report.append("Phone: ").append(Build.MANUFACTURER).append(' ').append(Build.MODEL).append(" (")
                .append(Build.DEVICE).append("), Android ").append(Build.VERSION.RELEASE).append(" (API ")
                .append(Build.VERSION.SDK_INT).append("), build ").append(Build.DISPLAY).append('\n')
            val memory = ActivityManager.MemoryInfo()
            activities.getMemoryInfo(memory)
            report.append("Phone memory: ").append(memory.totalMem / (1024 * 1024)).append(" MB, ")
                .append(memory.availMem / (1024 * 1024)).append(" MB free now, memory class ")
                .append(activities.memoryClass).append(" MB (large ").append(activities.largeMemoryClass)
                .append(" MB)").append(if (activities.isLowRamDevice) ", a low-RAM phone" else "").append('\n')
            try {
                val info = context.packageManager.getPackageInfo(context.packageName, 0)
                report.append(APP_NAME).append(": ").append(info.versionName).append(" (").append(info.longVersionCode).append(")\n")
            } catch (_: Exception) {
                // The report is still useful without it.
            }
            val power = context.getSystemService(PowerManager::class.java)
            report.append("Battery optimisation: ")
                .append(if (power.isIgnoringBatteryOptimizations(context.packageName)) "off for $APP_NAME" else "on")
                .append(", background restricted: ").append(if (activities.isBackgroundRestricted) "yes" else "no")
                .append(" (now)\n")
        }

        private fun readTrace(exit: ApplicationExitInfo): ByteArray? = try {
            exit.traceInputStream?.use { input ->
                val out = ByteArrayOutputStream()
                val buffer = ByteArray(16 * 1024)
                val limit = if (exit.reason == ApplicationExitInfo.REASON_CRASH_NATIVE) Int.MAX_VALUE else MAX_TRACE_BYTES
                while (out.size() < limit) {
                    val n = input.read(buffer)
                    if (n <= 0) {
                        break
                    }
                    out.write(buffer, 0, minOf(n, limit - out.size()))
                }
                out.toByteArray()
            }
        } catch (e: IOException) {
            Log.w(TAG, "Couldn't read an exit's trace", e)
            null
        }

        private fun importance(importance: Int): String = when (importance) {
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND -> "on screen"
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE ->
                "in the background with its notification (foreground service)"
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE -> "visible"
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_PERCEPTIBLE -> "perceptible"
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_SERVICE -> "a background service"
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_CACHED -> "cached in the background"
            ActivityManager.RunningAppProcessInfo.IMPORTANCE_GONE -> "gone"
            else -> "importance $importance"
        }

        private fun reasonName(reason: Int): String = when (reason) {
            ApplicationExitInfo.REASON_EXIT_SELF -> "EXIT_SELF"
            ApplicationExitInfo.REASON_SIGNALED -> "SIGNALED"
            ApplicationExitInfo.REASON_LOW_MEMORY -> "LOW_MEMORY"
            ApplicationExitInfo.REASON_CRASH -> "CRASH"
            ApplicationExitInfo.REASON_CRASH_NATIVE -> "CRASH_NATIVE"
            ApplicationExitInfo.REASON_ANR -> "ANR"
            ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> "INITIALIZATION_FAILURE"
            ApplicationExitInfo.REASON_PERMISSION_CHANGE -> "PERMISSION_CHANGE"
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "EXCESSIVE_RESOURCE_USAGE"
            ApplicationExitInfo.REASON_USER_REQUESTED -> "USER_REQUESTED"
            ApplicationExitInfo.REASON_USER_STOPPED -> "USER_STOPPED"
            ApplicationExitInfo.REASON_DEPENDENCY_DIED -> "DEPENDENCY_DIED"
            ApplicationExitInfo.REASON_OTHER -> "OTHER"
            ApplicationExitInfo.REASON_FREEZER -> "FREEZER"
            ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE -> "PACKAGE_STATE_CHANGE"
            ApplicationExitInfo.REASON_PACKAGE_UPDATED -> "PACKAGE_UPDATED"
            else -> "UNKNOWN"
        }
    }
}
