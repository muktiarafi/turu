package com.muktiarafi.turu.shared

import android.app.ActivityManager.RunningAppProcessInfo
import android.app.ApplicationExitInfo
import com.muktiarafi.turu.shared.CrashReports.TabLog
import com.muktiarafi.turu.shared.CrashReports.TabProcess
import com.muktiarafi.turu.shared.CrashReports.WindowTabs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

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
}
