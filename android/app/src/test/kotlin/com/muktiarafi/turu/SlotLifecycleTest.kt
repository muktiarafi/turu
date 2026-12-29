package com.muktiarafi.turu

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SlotLifecycleTest {
    @Test
    fun preStartSlotMessagesReturnSafeRepliesWithoutNativeDispatch() {
        // MSG_ATTACH must not be accepted before the engine starts so the shell retries later.
        assertEquals(0, preStartSlotMessageReply(SlotService.MSG_ATTACH))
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
    fun renewingSurfaceClearsOnSurfaceCreatedDestroyedOrTimeout() {
        val latch = SlotHandoverLatch()
        assertFalse(latch.canAttach())

        latch.onSurfaceCreated()
        assertTrue(latch.canAttach())

        // Renewal blocks attaches while the old poisoned surface is still valid.
        latch.onRenewStarted()
        assertTrue(latch.renewingSurface)
        assertFalse(latch.canAttach())

        // Destroying the old surface clears the latch; the next surfaceCreated is guaranteed fresh.
        latch.onSurfaceDestroyed()
        assertFalse(latch.surfaceValid)
        assertFalse(latch.renewingSurface)
        assertFalse(latch.canAttach())

        latch.onSurfaceCreated()
        assertTrue(latch.canAttach())

        // If an OEM keeps the surface alive across INVISIBLE -> VISIBLE without callbacks, timeout clears it.
        latch.onRenewStarted()
        assertFalse(latch.canAttach())
        assertTrue(latch.onRenewTimeout())
        assertFalse(latch.onRenewTimeout())
        assertTrue(latch.canAttach())

        // Timeout is a no-op once surfaceCreated or surfaceDestroyed already cleared the latch.
        latch.onRenewStarted()
        latch.onSurfaceCreated()
        assertFalse(latch.onRenewTimeout())
        latch.onRenewStarted()
        latch.onSurfaceDestroyed()
        assertFalse(latch.onRenewTimeout())
    }

    @Test
    fun handingLatchNeverLeaksAcrossMismatchClearOrStaleSlot() {
        val latch = SlotHandoverLatch()
        latch.startHanding(token = 42, slot = 3)
        assertEquals(42, latch.handingToken)
        assertEquals(3, latch.handingSlot)

        // Mismatched token does not clear the in-flight handover.
        assertNull(latch.completeHanding(token = 41))
        assertEquals(42, latch.handingToken)

        // Unrelated slot clear does not disturb slot 3's handover.
        assertFalse(latch.clearHandingFor(2))
        assertEquals(42, latch.handingToken)

        // Connected set still containing slot 3 keeps the handover alive.
        assertFalse(latch.clearStaleHanding(setOf(1, 3)))
        assertEquals(42, latch.handingToken)

        // Disconnected slot clears the stale handover so handOver() cannot wedge.
        assertTrue(latch.clearStaleHanding(setOf(1, 2)))
        assertEquals(0, latch.handingToken)
        assertEquals(0, latch.handingSlot)

        // Matching token completes and clears both fields.
        latch.startHanding(token = 77, slot = 5)
        assertEquals(5, latch.completeHanding(token = 77))
        assertEquals(0, latch.handingToken)
        assertEquals(0, latch.handingSlot)
        assertNull(latch.completeHanding(token = 77))

        // Explicit slot clear (stopSlot / handleSlotDisconnected / hide) clears both fields.
        latch.startHanding(token = 88, slot = 4)
        assertTrue(latch.clearHandingFor(4))
        assertEquals(0, latch.handingToken)
        assertEquals(0, latch.handingSlot)

        // Unconditional clearHanding resets both fields regardless of slot.
        latch.startHanding(token = 99, slot = 6)
        latch.clearHanding()
        assertEquals(0, latch.handingToken)
        assertEquals(0, latch.handingSlot)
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
