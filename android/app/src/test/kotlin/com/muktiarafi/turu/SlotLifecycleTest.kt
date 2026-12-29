package com.muktiarafi.turu

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SlotLifecycleTest {
    @Test
    fun preStartSlotMessagesReturnSafeRepliesWithoutNativeDispatch() {
        // MSG_ATTACH must not be accepted before the engine starts so the shell retries later.
        assertEquals(0, preStartSlotMessageReply(SlotService.MSG_ATTACH))
        assertEquals(0, preStartSlotMessageReply(SlotService.MSG_RENEW_FOREGROUND))
        // MSG_DETACH succeeds immediately because no surface is attached yet.
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_DETACH))
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_HELLO))
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_ASK_READY))
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_ON_SCREEN))
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_TO_CLIENT))
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_RESIZE))
        assertEquals(1, preStartSlotMessageReply(SlotService.MSG_TOUCH))
        assertEquals(-1, preStartSlotMessageReply(999))
    }

    @Test
    fun aKillByTheShellIsNotAndroids() {
        val signaled = ApplicationExitInfo.REASON_SIGNALED
        val notes = listOf("", "x y", "41 1000", "42 100000")
        assertTrue(CrashReports.killedByShell(notes, pid = 42, reason = signaled, status = 9, timestamp = 100_200))
        assertFalse("another process", CrashReports.killedByShell(notes, pid = 43, reason = signaled, status = 9, timestamp = 100_200))
        assertFalse("the PID used again", CrashReports.killedByShell(notes, pid = 41, reason = signaled, status = 9, timestamp = 100_200))
        assertFalse("it crashed first", CrashReports.killedByShell(notes, pid = 42, reason = signaled, status = 6, timestamp = 100_200))
        val memory = ApplicationExitInfo.REASON_LOW_MEMORY
        assertFalse(CrashReports.killedByShell(notes, pid = 42, reason = memory, status = 9, timestamp = 100_200))
    }

    @Test
    fun aRefusedStartHidesNoCrash() {
        val crash = CrashReports.ProcessExit(1_000, ApplicationExitInfo.REASON_CRASH_NATIVE, 11)
        val refused = CrashReports.ProcessExit(2_000, ApplicationExitInfo.REASON_EXIT_SELF, CrashReports.EXIT_NOT_STARTED)
        val closed = CrashReports.ProcessExit(3_000, ApplicationExitInfo.REASON_EXIT_SELF, 0)
        assertEquals(crash, CrashReports.lastRealExit(listOf(refused, crash)))
        assertEquals(closed, CrashReports.lastRealExit(listOf(closed, refused, crash)))
        assertEquals(null, CrashReports.lastRealExit(listOf(refused)))
        assertFalse(CrashReports.isUnexpectedExit(ApplicationExitInfo.REASON_EXIT_SELF, CrashReports.EXIT_NOT_STARTED))
    }

    @Test
    fun fatalInitExitStatusIsUnexpectedAndGetsClearSummary() {
        assertTrue(CrashReports.isUnexpectedExit(ApplicationExitInfo.REASON_EXIT_SELF, CrashReports.EXIT_INIT_FAILED))
        assertFalse(CrashReports.isUnexpectedExit(ApplicationExitInfo.REASON_EXIT_SELF, 0))
        assertFalse(CrashReports.isUnexpectedExit(ApplicationExitInfo.REASON_EXIT_SELF, 86))
        assertFalse(CrashReports.isUnexpectedExit(ApplicationExitInfo.REASON_EXIT_SELF, 87))
        assertFalse(CrashReports.idle(ApplicationExitInfo.REASON_EXIT_SELF, 400, 0, null, CrashReports.EXIT_INIT_FAILED))
        assertFalse(
            CrashReports.windowEndedAlone(
                ApplicationExitInfo.REASON_EXIT_SELF,
                CrashReports.EXIT_INIT_FAILED,
                CrashReports.WindowTabs(listOf(CrashReports.TabProcess("c1", true)), emptyList()),
            ),
        )
        assertEquals(
            "Turu failed to start (exit 88)",
            CrashReports.summaryFor(
                ApplicationExitInfo.REASON_EXIT_SELF,
                status = CrashReports.EXIT_INIT_FAILED,
                description = null,
            ),
        )
        assertEquals(
            "Turu failed to start: No graphics API worked (exit 88)",
            CrashReports.summaryFor(
                ApplicationExitInfo.REASON_EXIT_SELF,
                status = CrashReports.EXIT_INIT_FAILED,
                description = "No graphics API worked",
            ),
        )
        assertEquals(
            "Turu exited with status 42",
            CrashReports.summaryFor(
                ApplicationExitInfo.REASON_EXIT_SELF,
                status = 42,
                description = null,
            ),
        )
    }

    @Test
    fun switchingInstallUnknownAppsIsNotAFailure() {
        val other = ApplicationExitInfo.REASON_OTHER
        assertFalse(CrashReports.isUnexpectedExit(other, 0, "REQUEST_INSTALL_PACKAGES changed."))
        // The phone's cleaners end Turu with the same reason.
        assertTrue(CrashReports.isUnexpectedExit(other, 0, "OneKeyClean"))
        assertTrue(CrashReports.isUnexpectedExit(other, 0, null))
        assertTrue(CrashReports.isUnexpectedExit(ApplicationExitInfo.REASON_SIGNALED, 9, "REQUEST_INSTALL_PACKAGES changed."))
    }

    @Test
    fun aSlotWithoutAnEngineStartsOneOnlyWhenAskedTo() {
        // Android's own restart, after too many failures.
        assertEquals(PreStartCommand.NONE, preStartCommand(hasIntent = false, action = null))
        // The shell's start, and the notification's buttons that start something.
        assertEquals(PreStartCommand.START, preStartCommand(hasIntent = true, action = null))
        assertEquals(PreStartCommand.START, preStartCommand(hasIntent = true, action = SlotService.ACTION_START))
        assertEquals(PreStartCommand.START, preStartCommand(hasIntent = true, action = SlotService.ACTION_START_AGAIN))
        // Buttons for an engine that's gone.
        for (action in listOf(SlotService.ACTION_STOP, SlotService.ACTION_PAUSE, SlotService.ACTION_QUIT_CANCEL)) {
            assertEquals(PreStartCommand.NONE, preStartCommand(hasIntent = true, action = action))
        }
        for (action in listOf(SlotService.ACTION_QUIT, SlotService.ACTION_QUIT_NOW)) {
            assertEquals(PreStartCommand.QUIT, preStartCommand(hasIntent = true, action = action))
        }
    }

    @Test
    fun aFailureThatCouldNotBeCountedStopsAndroidsRestartsToo() {
        val self = ApplicationExitInfo.REASON_EXIT_SELF
        fun exit(status: Int, reason: Int = self) = CrashReports.ProcessExit(1_000, reason, status)
        assertTrue(restartMayStartEngine(counted = true, lastExit = null))
        assertTrue(restartMayStartEngine(counted = true, lastExit = exit(CrashReports.EXIT_INIT_FAILED)))
        assertFalse(restartMayStartEngine(counted = false, lastExit = null))
        assertFalse(restartMayStartEngine(counted = true, lastExit = exit(CrashReports.EXIT_INIT_UNCOUNTED)))
        // It came up later, and Android killed it.
        assertTrue(restartMayStartEngine(counted = true, lastExit = exit(CrashReports.EXIT_INIT_UNCOUNTED, ApplicationExitInfo.REASON_SIGNALED)))
        assertTrue(CrashReports.isUnexpectedExit(self, CrashReports.EXIT_INIT_UNCOUNTED))
    }
}
