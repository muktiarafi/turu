package com.muktiarafi.turu

import android.app.ActivityManager.RunningAppProcessInfo
import android.app.ApplicationExitInfo
import com.muktiarafi.turu.CrashReports.TabLog
import com.muktiarafi.turu.CrashReports.TabProcess
import com.muktiarafi.turu.CrashReports.WindowTabs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

/**
 * How exit reports tell a process that ran something from one that sat idle ([CrashReports.idle]),
 * with what 0.4.0-beta.4's reports said ("Was:", "Tabs at the end:").
 */
class CrashReportsTest {
    private val cached = RunningAppProcessInfo.IMPORTANCE_CACHED
    private val service = RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE
    private val lowMemory = ApplicationExitInfo.REASON_LOW_MEMORY
    private val other = ApplicationExitInfo.REASON_OTHER
    private val noTabs = WindowTabs(emptyList(), emptyList())

    @Test
    fun cachedWithNothingRunningIsIdle() {
        // "empty #9" on a realme: the window's process, cached, 12 MB, no tab's process.
        assertTrue(CrashReports.idle(other, cached, null, noTabs))
        // The window's process cleared for memory (TURU-ANDROID-A), cached.
        assertTrue(CrashReports.idle(lowMemory, cached, null, noTabs))
        // A tab's process started after the window's ended doesn't make it busy.
        assertTrue(CrashReports.idle(lowMemory, cached, null, WindowTabs(listOf(TabProcess("c1", false)), emptyList())))
    }

    @Test
    fun aTabsProcessPlayingIsNotIdle() {
        // A slot cleared for memory, and one by Xiaomi's GarbageClean: each "foreground service",
        // "Tabs at the end: 1".
        assertFalse(CrashReports.idle(lowMemory, service, 1, null))
        assertFalse(CrashReports.idle(other, service, 1, null))
        // Its foreground service alone keeps it from idle, whatever its tabs log says.
        assertFalse(CrashReports.idle(lowMemory, service, null, null))
        assertFalse(CrashReports.idle(other, service, 0, noTabs))
        // The window on screen.
        assertFalse(CrashReports.idle(lowMemory, RunningAppProcessInfo.IMPORTANCE_FOREGROUND, null, noTabs))
        // A tab open in it.
        assertFalse(CrashReports.idle(lowMemory, cached, 1, null))
        // Something used the CPU.
        assertFalse(CrashReports.idle(ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE, cached, null, noTabs))
        assertFalse(CrashReports.idle(ApplicationExitInfo.REASON_CRASH_NATIVE, cached, null, null))
        assertFalse(CrashReports.idle(lowMemory, RunningAppProcessInfo.IMPORTANCE_GONE, null, null))
    }

    @Test
    fun tabsThatMayHaveOutlivedTheWindowAreNotIdle() {
        // A process running now that started before: the window alone.
        assertFalse(CrashReports.idle(lowMemory, cached, null, WindowTabs(listOf(TabProcess("c1", true)), emptyList())))
        // Its start unreadable: neither, the report says why.
        assertFalse(CrashReports.idle(lowMemory, cached, null, WindowTabs(listOf(TabProcess("c2", null)), emptyList())))
        // No process now, but a memory log that played on past the exit: a tab that ended since.
        assertFalse(CrashReports.idle(lowMemory, cached, null, WindowTabs(emptyList(), listOf(TabLog(20630, 0)))))
    }

    @Test
    fun aMemoryLogPlaysOnWithAReadingAMinuteAfterTheExit() {
        val exit = 1_000_000L
        assertTrue(CrashReports.playedOn(exit - 1_000, exit + 61_000, exit))
        // Its last reading came before the same sweep cut it.
        assertFalse(CrashReports.playedOn(exit - 1_000, exit + 30_000, exit))
        // Started after the exit: a slot started again.
        assertFalse(CrashReports.playedOn(exit + 1, exit + 600_000, exit))
        // Started later in the exit's second: the header's whole second reads as before it.
        assertFalse(CrashReports.playedOn(exit - 500, exit + 600_000, exit))
        assertTrue(CrashReports.playedOn(exit - 1_000, exit + 600_000, exit))
    }

    @Test
    fun memoryLogHeadersGiveTheirStart() {
        val header = "Turu 0.4.0-beta.4 memory, process 20630, started 2026-11-30 13:26:47 +0700"
        assertEquals(1_796_020_007_000L, CrashReports.logStarted(header))
        assertNull(CrashReports.logStarted("13:26:47 up 0 min, 1 tab"))
        assertNull(CrashReports.logStarted(""))
    }

    @Test
    fun eachProcessGetsItsOwnReportName() {
        val time = "2026-12-01_06-58-59"
        assertEquals("exit-$time-signaled", CrashReports.reportName(time, "SIGNALED", "com.muktiarafi.turu"))
        // Two tabs killed in the same second: one file each.
        assertEquals("exit-$time-signaled-c1", CrashReports.reportName(time, "SIGNALED", "com.muktiarafi.turu:c1"))
        assertEquals("exit-$time-signaled-c3", CrashReports.reportName(time, "SIGNALED", "com.muktiarafi.turu:c3"))
        assertEquals("exit-$time-low_memory", CrashReports.reportName(time, "LOW_MEMORY", null))
    }

    @Test
    fun tabProcessesAreDescribed() {
        val processes = listOf(TabProcess("c1", true), TabProcess("c2", null), TabProcess("c3", true))
        assertEquals("none", CrashReports.describeTabProcesses(emptyList()))
        assertEquals(
            "c1 (started before it), c2 (start unreadable), c3 (started before it)",
            CrashReports.describeTabProcesses(processes),
        )
        assertEquals("none", CrashReports.tabProcessesTag(emptyList()))
        assertEquals("2 before, 1 unreadable", CrashReports.tabProcessesTag(processes))
        assertEquals("1 after", CrashReports.tabProcessesTag(listOf(TabProcess("c4", false))))
        assertEquals("none", CrashReports.describeTabLogs(emptyList()))
        val logs = CrashReports.describeTabLogs(listOf(TabLog(3929, 0), TabLog(3930, 0)))
        val reading = """\(last reading \d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\)"""
        assertTrue(logs, Regex("pid 3929 $reading, pid 3930 $reading").matches(logs))
    }

    @Test
    fun transsionOemDetection() {
        assertTrue(CrashReports.transsion(manufacturer = "itel", brand = null))
        assertTrue(CrashReports.transsion(manufacturer = "ITEL MOBILE LIMITED", brand = "itel"))
        assertTrue(CrashReports.transsion(manufacturer = "  ITEL MOBILE LIMITED  ", brand = null))
        assertTrue(CrashReports.transsion(manufacturer = null, brand = "Infinix"))
        assertTrue(CrashReports.transsion(manufacturer = "INFINIX MOBILITY LIMITED", brand = null))
        assertTrue(CrashReports.transsion(manufacturer = null, brand = "TECNO"))
        assertTrue(CrashReports.transsion(manufacturer = "TECNO MOBILE LIMITED", brand = null))
        assertTrue(CrashReports.transsion(manufacturer = "TRANSSION", brand = null))

        assertFalse(CrashReports.transsion(manufacturer = "Intel", brand = "Intel"))
        assertFalse(CrashReports.transsion(manufacturer = "samsung", brand = "samsung"))
        assertFalse(CrashReports.transsion(manufacturer = "Google", brand = "google"))
        assertFalse(CrashReports.transsion(manufacturer = null, brand = null))
        assertFalse(CrashReports.transsion(manufacturer = "", brand = "   "))
    }

    @Test
    fun colorOsOemDetection() {
        assertTrue(CrashReports.colorOs(manufacturer = "OPPO", brand = null))
        assertTrue(CrashReports.colorOs(manufacturer = null, brand = "realme"))
        assertTrue(CrashReports.colorOs(manufacturer = "OnePlus", brand = null))
        assertFalse(CrashReports.colorOs(manufacturer = "ITEL MOBILE LIMITED", brand = "itel"))
        assertFalse(CrashReports.colorOs(manufacturer = "Google", brand = "google"))
        assertFalse(CrashReports.colorOs(manufacturer = null, brand = ""))
    }

    @Test
    fun hintForOemsAndReasons() {
        val transsionHint = CrashReports.hintFor(
            reason = ApplicationExitInfo.REASON_FREEZER,
            appName = "Turu",
            memoryHint = "Close other tabs",
            manufacturer = "ITEL MOBILE LIMITED",
            brand = "itel",
        )
        assertTrue(transsionHint != null && "Phone Master" in transsionHint && "Power Marathon" in transsionHint)
        assertFalse('\u2014' in transsionHint!!)

        val colorOsHint = CrashReports.hintFor(
            reason = ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
            appName = "Turu",
            memoryHint = "Close other tabs",
            manufacturer = "OPPO",
            brand = "OPPO",
        )
        assertTrue(colorOsHint != null && "ColorOS" in colorOsHint && "App battery management" in colorOsHint)
        assertFalse('\u2014' in colorOsHint!!)

        val genericHint = CrashReports.hintFor(
            reason = ApplicationExitInfo.REASON_SIGNALED,
            appName = "Turu",
            memoryHint = "Close other tabs",
            manufacturer = "Google",
            brand = "google",
        )
        assertTrue(genericHint != null && "HiOS/XOS/itel OS" in genericHint && "ColorOS" in genericHint)
        assertFalse('\u2014' in genericHint!!)

        assertEquals(
            "Close other tabs",
            CrashReports.hintFor(
                reason = ApplicationExitInfo.REASON_LOW_MEMORY,
                appName = "Turu",
                memoryHint = "Close other tabs",
                manufacturer = "ITEL MOBILE LIMITED",
                brand = "itel",
            ),
        )
        assertNull(
            CrashReports.hintFor(
                reason = ApplicationExitInfo.REASON_LOW_MEMORY,
                appName = "Turu",
                memoryHint = "",
                manufacturer = "ITEL MOBILE LIMITED",
                brand = "itel",
            ),
        )
        assertNull(
            CrashReports.hintFor(
                reason = ApplicationExitInfo.REASON_CRASH_NATIVE,
                appName = "Turu",
                memoryHint = "Close other tabs",
                manufacturer = "ITEL MOBILE LIMITED",
                brand = "itel",
            ),
        )
    }

    @Test
    fun signaledNativeCrashSignalsAreDistinguishedFromOsKills() {
        val signaled = ApplicationExitInfo.REASON_SIGNALED
        val nativeSignals = listOf(4, 5, 6, 7, 8, 11, 31)
        val osKillSignals = listOf(0, 1, 2, 3, 9, 15)

        for (sig in nativeSignals) {
            assertTrue("signal $sig should be native crash", CrashReports.isNativeCrashSignal(sig))
            assertFalse(
                "cached native crash signal $sig must not be idle",
                CrashReports.idle(signaled, cached, 0, noTabs, status = sig),
            )
            assertFalse(
                "window native crash signal $sig must not be windowEndedAlone",
                CrashReports.windowEndedAlone(
                    signaled,
                    sig,
                    WindowTabs(listOf(TabProcess("c1", true)), emptyList()),
                ),
            )
            for ((manufacturer, brand) in listOf("Google" to "google", "OPPO" to "OPPO", "ITEL MOBILE LIMITED" to "itel")) {
                assertNull(
                    "signal $sig must not show battery-saver hint on $brand",
                    CrashReports.hintFor(signaled, "Turu", "mem", manufacturer, brand, status = sig),
                )
            }
        }

        for (sig in osKillSignals) {
            assertFalse("signal $sig should not be native crash", CrashReports.isNativeCrashSignal(sig))
            assertTrue(
                "cached OS kill signal $sig stays idle",
                CrashReports.idle(signaled, cached, 0, noTabs, status = sig),
            )
            assertTrue(
                "window OS kill signal $sig stays windowEndedAlone",
                CrashReports.windowEndedAlone(
                    signaled,
                    sig,
                    WindowTabs(listOf(TabProcess("c1", true)), emptyList()),
                ),
            )
            val hint = CrashReports.hintFor(signaled, "Turu", "mem", "Google", "google", status = sig)
            assertTrue("signal $sig should keep battery-saver hint", hint != null && "battery saver" in hint)
        }

        assertEquals(
            "Turu crashed: native code aborted (signal 6)",
            CrashReports.summaryFor(signaled, status = 6, description = null),
        )
        assertEquals(
            "Turu crashed: native code aborted (signal 6) (abort)",
            CrashReports.summaryFor(signaled, status = 6, description = "abort"),
        )
        for (sig in listOf(4, 5, 7, 8, 11, 31)) {
            assertEquals(
                "Turu crashed in native code (signal $sig)",
                CrashReports.summaryFor(signaled, status = sig, description = null),
            )
        }
        // windowEndedAlone with only tab logs (no live process list) still rejects native crashes.
        val logsOnly = WindowTabs(emptyList(), listOf(TabLog(20630, 0)))
        assertFalse(CrashReports.windowEndedAlone(signaled, 6, logsOnly))
        assertTrue(CrashReports.windowEndedAlone(signaled, 9, logsOnly))
        // Non-SIGNALED reasons carrying status = 6 keep their existing idle/hint/window classification.
        assertTrue(CrashReports.idle(other, cached, 0, noTabs, status = 6))
        assertTrue(CrashReports.idle(lowMemory, cached, 0, noTabs, status = 6))
        assertTrue(CrashReports.windowEndedAlone(other, 6, WindowTabs(listOf(TabProcess("c1", true)), emptyList())))
        assertEquals(
            "mem",
            CrashReports.hintFor(lowMemory, "Turu", "mem", "Google", "google", status = 6),
        )
        assertTrue(
            CrashReports.hintFor(other, "Turu", "mem", "Google", "google", status = 6) != null,
        )
        assertEquals(
            "The system killed Turu (signal 9)",
            CrashReports.summaryFor(signaled, status = 9, description = null),
        )
        assertEquals(
            "The system killed Turu (signal 15) (stop)",
            CrashReports.summaryFor(signaled, status = 15, description = "stop"),
        )
        assertEquals(
            "Turu crashed: native code aborted (signal 6)",
            CrashReports.summaryFor(ApplicationExitInfo.REASON_CRASH_NATIVE, status = 6, description = null),
        )
        assertEquals(
            "Turu crashed in native code (signal 11)",
            CrashReports.summaryFor(ApplicationExitInfo.REASON_CRASH_NATIVE, status = 11, description = null),
        )
        assertEquals(
            "Android cleared Turu from the background while nothing ran in it (low memory)",
            CrashReports.summaryFor(lowMemory, status = 0, description = null, kind = CrashReports.ExitKind.IDLE),
        )
    }

    @Test
    fun slotStartStampIdentifiesRunningTabsWithoutProc() {
        val base = Files.createTempDirectory("crash-reports-slot-start").toFile()
        val dir = File(base, "nested/crash") // nonexistent initially
        try {
            val exitAt = 1_798_000_000_500L
            // Creates missing parent dir and records millisecond precision + boot count.
            CrashReports.writeSlotStart(dir, 1001, exitAt - 1, bootCount = 7)
            assertEquals(true, CrashReports.startedBeforeExit(dir, 1001, exitAt, currentBootCount = 7))

            // Stale stamp from an earlier boot (PID reuse after reboot) is rejected.
            assertNull(CrashReports.readSlotStart(dir, 1001, currentBootCount = 8))
            assertNull(CrashReports.startedBeforeExit(dir, 1001, exitAt, currentBootCount = 8))

            // Started at or after the exit: not before.
            CrashReports.writeSlotStart(dir, 1002, exitAt, bootCount = 7)
            assertEquals(false, CrashReports.startedBeforeExit(dir, 1002, exitAt, currentBootCount = 7))
            CrashReports.writeSlotStart(dir, 1003, exitAt + 50, bootCount = 7)
            assertEquals(false, CrashReports.startedBeforeExit(dir, 1003, exitAt, currentBootCount = 7))

            // PID reuse overwrites an older stamp.
            CrashReports.writeSlotStart(dir, 1001, exitAt + 5_000, bootCount = 7)
            assertEquals(false, CrashReports.startedBeforeExit(dir, 1001, exitAt, currentBootCount = 7))

            // Stamp takes precedence over same-second log header and /proc fallback.
            val startedSec = 1_796_020_007_000L
            File(dir, "tabs-1006.log").writeText(
                "Turu 0.5.0-beta.1 tabs, process 1006, started 2026-11-30 13:26:47 +0700\n",
            )
            CrashReports.writeSlotStart(dir, 1006, startedSec + 200, bootCount = 7)
            assertEquals(
                true,
                CrashReports.startedBeforeExit(dir, 1006, startedSec + 500, currentBootCount = 7) {
                    startedSec + 900
                },
            )

            // Malformed, truncated (no trailing newline), negative, or pre-2020 stamps are rejected.
            File(dir, "slot-1004.started").writeText("not-a-number\n")
            assertNull(CrashReports.startedBeforeExit(dir, 1004, exitAt))
            assertEquals(true, CrashReports.startedBeforeExit(dir, 1004, exitAt) { exitAt - 10 })
            File(dir, "slot-1005.started").writeText("1798000000000") // missing trailing newline
            assertNull(CrashReports.readSlotStart(dir, 1005))
            File(dir, "slot-1007.started").writeText("1798\n") // truncated prefix below MIN_VALID_EPOCH_MS
            assertNull(CrashReports.readSlotStart(dir, 1007))
            File(dir, "slot-1008.started").writeText("-5\n")
            assertNull(CrashReports.readSlotStart(dir, 1008))
            File(dir, "slot-1009.started").writeText("${exitAt - 1} badboot\n")
            assertNull(CrashReports.readSlotStart(dir, 1009, currentBootCount = 7))
        } finally {
            base.deleteRecursively()
        }
    }

    @Test
    fun tabLogHeaderFallbackRespectsWholeSecondPrecision() {
        val dir = Files.createTempDirectory("crash-reports-log-fallback").toFile()
        try {
            // 2026-11-30 13:26:47 +0700 == 1_796_020_007_000L
            val startedSec = 1_796_020_007_000L
            File(dir, "tabs-2001.log").writeText(
                "Turu 0.5.0-beta.1 tabs, process 2001, started 2026-11-30 13:26:47 +0700\n" +
                    "13:26:47 1 tab, at most 1 this run: tab 1 in game\n",
            )
            // Exit in a later second -> unambiguously started before.
            assertEquals(true, CrashReports.startedBeforeExit(dir, 2001, startedSec + 1_000))
            // Exit in the same second -> ambiguous (header truncated to seconds), falls through.
            assertNull(CrashReports.startedBeforeExit(dir, 2001, startedSec + 500))
            assertEquals(false, CrashReports.startedBeforeExit(dir, 2001, startedSec + 500) { startedSec + 800 })
            // Exit at exact start second or earlier -> unambiguously not before (trueStart >= startedSec).
            assertEquals(false, CrashReports.startedBeforeExit(dir, 2001, startedSec))
            assertEquals(false, CrashReports.startedBeforeExit(dir, 2001, startedSec - 1))

            // Memory log initialized in a later second must NOT contradict an earlier same-second tabs log.
            File(dir, "memory-2001.log").writeText(
                "Turu 0.5.0-beta.1 memory, process 2001, started 2026-11-30 13:26:48 +0700\n",
            )
            assertNull(CrashReports.startedBeforeExit(dir, 2001, startedSec + 500))
            assertEquals(true, CrashReports.startedBeforeExit(dir, 2001, startedSec + 500) { startedSec + 100 })

            // Empty/malformed tabs log falls through to memory log and /proc.
            File(dir, "tabs-2002.log").writeText("")
            File(dir, "memory-2002.log").writeText(
                "Turu 0.5.0-beta.1 memory, process 2002, started 2026-11-30 13:26:47 +0700\n",
            )
            assertEquals(true, CrashReports.startedBeforeExit(dir, 2002, startedSec + 2_000))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun resolveTabProcessesRetriesBrieflyForFreshlyForkedSlot() {
        val dir = Files.createTempDirectory("crash-reports-retry").toFile()
        try {
            val exitAt = 1_798_000_000_500L
            CrashReports.writeSlotStart(dir, 4001, exitAt - 10_000, bootCount = 3)
            CrashReports.writeSlotStart(dir, 4010, exitAt - 10_000, bootCount = 3)
            var sleeps = 0
            val result = CrashReports.resolveTabProcesses(
                runningTabs = listOf("c10" to 4010, "c2" to 4002, "c1" to 4001),
                dir = dir,
                exitTimestamp = exitAt,
                currentBootCount = 3,
                sleepMs = {
                    sleeps++
                    // Simulate :c2 finishing writeSlotStart after the first retry sleep.
                    if (sleeps == 1) {
                        CrashReports.writeSlotStart(dir, 4002, exitAt + 500, bootCount = 3)
                    }
                },
            )
            assertEquals(1, sleeps)
            assertEquals(listOf(TabProcess("c1", true), TabProcess("c2", false), TabProcess("c10", true)), result)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun tabLogsAcrossReadsBothMemoryAndTabsLogsAndDeduplicatesByPid() {
        val dir = Files.createTempDirectory("crash-reports-tab-logs").toFile()
        try {
            val startedSec = 1_796_020_007_000L
            val exitAt = startedSec + 10_000L

            // No Flash slot: only tabs-<pid>.log, updated > 60s past exit.
            val liteTabs = File(dir, "tabs-3001.log")
            liteTabs.writeText(
                "Turu 0.5.0-beta.1 tabs, process 3001, started 2026-11-30 13:26:47 +0700\n" +
                    "13:28:00 1 tab, at most 1 this run: tab 1 in game, script running\n",
            )
            liteTabs.setLastModified(exitAt + 90_000L)

            // Ruffle slot: both memory-<pid>.log and tabs-<pid>.log; keeps latest (memory newer).
            val ruffleTabs = File(dir, "tabs-3002.log")
            ruffleTabs.writeText(
                "Turu 0.5.0-beta.1 tabs, process 3002, started 2026-11-30 13:26:47 +0700\n",
            )
            ruffleTabs.setLastModified(exitAt + 70_000L)
            val ruffleMem = File(dir, "memory-3002.log")
            ruffleMem.writeText(
                "Turu 0.5.0-beta.1 memory, process 3002, started 2026-11-30 13:26:47 +0700\n",
            )
            ruffleMem.setLastModified(exitAt + 120_000L)

            // Ruffle slot where tabs log is newer than memory log.
            val newerTabs = File(dir, "tabs-3004.log")
            newerTabs.writeText(
                "Turu 0.5.0-beta.1 tabs, process 3004, started 2026-11-30 13:26:47 +0700\n",
            )
            newerTabs.setLastModified(exitAt + 150_000L)
            val olderMem = File(dir, "memory-3004.log")
            olderMem.writeText(
                "Turu 0.5.0-beta.1 memory, process 3004, started 2026-11-30 13:26:47 +0700\n",
            )
            olderMem.setLastModified(exitAt + 80_000L)

            // Excluded: exited process's own log, <= 60s past exit, same-second start, malformed file.
            val ownTabs = File(dir, "tabs-3003.log")
            ownTabs.writeText("Turu 0.5.0-beta.1 tabs, process 3003, started 2026-11-30 13:26:47 +0700\n")
            ownTabs.setLastModified(exitAt + 120_000L)

            val tooEarly = File(dir, "tabs-3005.log")
            tooEarly.writeText("Turu 0.5.0-beta.1 tabs, process 3005, started 2026-11-30 13:26:47 +0700\n")
            tooEarly.setLastModified(exitAt + 60_000L)

            val sameSecond = File(dir, "tabs-3006.log")
            sameSecond.writeText("Turu 0.5.0-beta.1 tabs, process 3006, started 2026-11-30 13:26:57 +0700\n")
            sameSecond.setLastModified(exitAt + 120_000L)

            File(dir, "tabs-3007.log").writeText("")

            val logs = CrashReports.tabLogsAcross(dir, exitPid = 3003, exitTimestamp = exitAt)
            assertEquals(
                listOf(
                    TabLog(3001, exitAt + 90_000L),
                    TabLog(3002, exitAt + 120_000L),
                    TabLog(3004, exitAt + 150_000L),
                ),
                logs,
            )
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun aKillOfASlotWithoutAnEngineIsNotReported() {
        val dir = Files.createTempDirectory("crash-reports-no-engine").toFile()
        try {
            val notes = File(dir, "no-engine-c1.log")
            CrashReports.noteEngine(notes, 100, started = false, now = 50_000)
            val signaled = ApplicationExitInfo.REASON_SIGNALED
            fun skipped(process: String = "turu:c1", pid: Int = 100, reason: Int = signaled, status: Int = 9, at: Long = 60_000) =
                CrashReports.killedWithoutEngine(dir, process, pid, reason, status, at)
            assertTrue(skipped())
            assertTrue(skipped(reason = ApplicationExitInfo.REASON_LOW_MEMORY, status = 0))
            assertFalse("it had an engine", skipped(pid = 200))
            assertFalse("another slot's", skipped(process = "turu:c2"))
            assertFalse("the window's, with the same PID", skipped(process = "turu"))
            assertFalse("an earlier process with its PID", skipped(at = 10_000))
            assertFalse("it crashed", skipped(status = 6))
            assertFalse("it crashed", skipped(reason = ApplicationExitInfo.REASON_CRASH, status = 0))
            // Someone started the tab in it after all, or a later process has its PID.
            CrashReports.noteEngine(notes, 300, started = false, now = 55_000)
            CrashReports.noteEngine(notes, 100, started = true, now = 56_000)
            assertFalse("its engine started", skipped())
            assertTrue(skipped(pid = 300))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun deleteStaleProcessFilesCleansLogsAndSlotStartStamps() {
        val dir = Files.createTempDirectory("crash-reports-cleanup").toFile()
        try {
            val keep = listOf(
                File(dir, "memory-100.log"),
                File(dir, "tabs-100.log"),
                File(dir, "slot-100.started"),
                File(dir, ".tmp-slot-100.started"),
                File(dir, "init-error-100.txt"),
                File(dir, "no-engine-c1.log"),
                File(dir, "collect.lock"),
                File(dir, ".seen"),
                File(dir, "exit-2026-12-23_11-17-00-low_memory.txt"),
            )
            val stale = listOf(
                File(dir, "memory-200.log"),
                File(dir, "tabs-200.log"),
                File(dir, "slot-200.started"),
                File(dir, ".tmp-slot-200.started"),
                File(dir, "init-error-200.txt"),
            )
            (keep + stale).forEach { it.writeText("x") }

            CrashReports.deleteStaleProcessFiles(dir, runningPids = setOf(100))

            keep.forEach { assertTrue("${it.name} should remain", it.exists()) }
            stale.forEach { assertFalse("${it.name} should be deleted", it.exists()) }
        } finally {
            dir.deleteRecursively()
        }
    }
}
