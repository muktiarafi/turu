package com.muktiarafi.turu

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SlotRecoveryTest {
    @Test
    fun initialStartIsNotDisturbedOnImmediateForegroundButArmsWatchdog() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)
        recovery.onStartSlot(2, nowMs = 1_000L)

        assertTrue(recovery.isOpen(1))
        assertFalse(recovery.isDisconnected(1))

        // Immediate onStart right after onCreate leaves initial binds undisturbed and arms watchdogs.
        val plan = recovery.onForeground(prioritize = 1, nowMs = 1_050L)
        assertEquals(emptyList<Int>(), plan.recoverNow)
        assertEquals(mapOf(1 to 5_950L, 2 to 5_950L), plan.watchdogs)
    }

    @Test
    fun stalledInitialBindRecoversAfterWatchdogOrForegroundOrDebouncedTabTap() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        // Too early: rapid tap doesn't churn an in-flight cold start.
        assertFalse(recovery.onTabSelected(1, foreground = true, nowMs = 2_500L))

        // Past debounce: tapping a stalled initial tab promotes it to recovery.
        assertTrue(recovery.onTabSelected(1, foreground = true, nowMs = 3_100L))
        assertTrue(recovery.isDisconnected(1))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 3_100L))

        // Returning to foreground after connectWatchdogMs on a never-connected slot recovers it immediately.
        recovery.onStartSlot(2, nowMs = 1_000L)
        val plan = recovery.onForeground(prioritize = 2, nowMs = 8_000L)
        assertEquals(listOf(2, 1), plan.recoverNow)
        assertEquals(emptyMap<Int, Long>(), plan.watchdogs)
    }

    @Test
    fun initialBindFailureIsDeferredWhenBackgroundedAndRecoveredOnForeground() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        assertNull(recovery.onInitialBindFailed(1, foreground = false))
        assertTrue(recovery.isDisconnected(1))
        val plan = recovery.onForeground(prioritize = 1, nowMs = 1_100L)
        assertEquals(listOf(1), plan.recoverNow)
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 1_100L))
    }

    @Test
    fun processDisconnectSupportsAllThreeWatchdogRetriesBeforeCapping() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)
        recovery.onConnected(1, 0L)
        recovery.onEngineReady(1)

        // Initial grace period after onServiceDisconnected.
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))

        // Attempt 1 runs -> watchdog schedules attempt 2 (max(6_000, 4_000) = 6_000).
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 3_000L))
        assertEquals(6_000L, recovery.watchdogDelayAfterAttempt(1, foreground = true))

        // Attempt 2 runs -> watchdog schedules attempt 3 (max(6_000, 8_000) = 8_000).
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 9_000L))
        assertEquals(8_000L, recovery.watchdogDelayAfterAttempt(1, foreground = true))

        // Attempt 3 runs -> exhausted, no more automatic watchdogs.
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 17_000L))
        assertNull(recovery.watchdogDelayAfterAttempt(1, foreground = true))
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 25_000L))
    }

    @Test
    fun processDisconnectFollowedByBindingDiedUpgradesScheduleWithoutBurningAttempt() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)
        recovery.onConnected(1, 0L)
        recovery.onEngineReady(1)

        // onServiceDisconnected schedules the grace-period delay without consuming an attempt.
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))
        // onBindingDied right after upgrades to the faster delay, still at attempt 0.
        assertEquals(500L, recovery.onDisconnected(1, bindingDead = true, foreground = true))
        // A later non-binding disconnect never downgrades BINDING_DIED back to PROCESS_DIED.
        assertEquals(500L, recovery.onDisconnected(1, bindingDead = false, foreground = true))

        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 2_000L))
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = true, foreground = true))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 4_000L))
        assertEquals(5_000L, recovery.onDisconnected(1, bindingDead = true, foreground = true))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 9_000L))
        // Exhausted after 3 automatic attempts.
        assertNull(recovery.onDisconnected(1, bindingDead = true, foreground = true))
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 15_000L))
    }

    @Test
    fun backgroundDisconnectsRecoverOnForegroundWithTargetPrioritized() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)
        recovery.onStartSlot(2, nowMs = 1_000L)
        recovery.onStartSlot(3, nowMs = 1_000L)
        recovery.onConnected(1, 0L)
        recovery.onConnected(2, 0L)
        recovery.onConnected(3, 0L)
        recovery.onEngineReady(1)
        recovery.onEngineReady(2)
        recovery.onEngineReady(3)

        assertNull(recovery.onDisconnected(1, bindingDead = false, foreground = false))
        assertNull(recovery.onDisconnected(3, bindingDead = true, foreground = false))

        // Slot 2 stayed connected; slot 3 is prioritized ahead of slot 1.
        val plan = recovery.onForeground(prioritize = 3, nowMs = 10_000L)
        assertEquals(listOf(3, 1), plan.recoverNow)
        assertEquals(emptyMap<Int, Long>(), plan.watchdogs)
        assertTrue(recovery.takeRecoveryAttempt(3, nowMs = 10_000L))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 10_000L))
        assertFalse(recovery.takeRecoveryAttempt(2, nowMs = 10_000L))
    }

    @Test
    fun onConnectedClearsDisconnectedStateAndOnlyEngineReadyResetsBackoff() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        assertEquals(500L, recovery.onDisconnected(1, bindingDead = true, foreground = true))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 2_000L))
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = true, foreground = true))

        // onConnected alone clears disconnected state without resetting attempts (prevents
        // infinite connect-then-exit-88 loops).
        recovery.onConnected(1, 0L)
        assertFalse(recovery.isDisconnected(1))
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 3_000L))
        // Pre-ready crash bumps attempt from 1 -> 2, returning DISCONNECT_DELAYS_MS[2] = 8_000.
        assertEquals(8_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))

        // Once the engine actually reaches ready, backoff resets to attempt 0.
        recovery.onEngineReady(1)
        assertFalse(recovery.isDisconnected(1))
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))
    }

    @Test
    fun preStartBoundSchedulesPromotionWithoutResettingAttemptsAndDefersInBackground() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        // Background pre-start bind stays marked disconnected so onStart promotes it.
        assertNull(recovery.onPreStartBound(1, foreground = false))
        assertTrue(recovery.isDisconnected(1))
        val plan = recovery.onForeground(prioritize = 1, nowMs = 2_000L)
        assertEquals(listOf(1), plan.recoverNow)

        // Foreground pre-start binds use the BINDING_DIED schedule and eventually cap out.
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 2_000L))
        recovery.onConnected(1, 0L)
        assertEquals(2_000L, recovery.onPreStartBound(1, foreground = true))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 4_000L))
        recovery.onConnected(1, 0L)
        assertEquals(5_000L, recovery.onPreStartBound(1, foreground = true))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 9_000L))
        recovery.onConnected(1, 0L)
        assertNull(recovery.onPreStartBound(1, foreground = true))
    }

    @Test
    fun connectBeforeFatalInitExitRemainsBounded() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        // Simulate OS BIND_AUTO_CREATE restarts that reconnect and crash before onEngineReady,
        // never giving takeRecoveryAttempt a chance to fire.
        recovery.onConnected(1, 0L)
        assertEquals(4_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))
        // Follow-up onBindingDied in the same death does not double-count.
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = true, foreground = true))

        recovery.onConnected(1, 0L)
        assertEquals(8_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))

        recovery.onConnected(1, 0L)
        assertNull(recovery.onDisconnected(1, bindingDead = false, foreground = true))
        assertTrue(recovery.isExhausted(1))
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 25_000L))
    }

    @Test
    fun backgroundPreReadyCrashesExhaustCapAndResetOnForeground() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        // 3 background BIND_AUTO_CREATE restart-then-crash cycles before onEngineReady.
        recovery.onConnected(1, 0L)
        assertNull(recovery.onDisconnected(1, bindingDead = false, foreground = false))
        assertFalse(recovery.isExhausted(1))

        recovery.onConnected(1, 0L)
        assertNull(recovery.onDisconnected(1, bindingDead = false, foreground = false))
        assertFalse(recovery.isExhausted(1))

        recovery.onConnected(1, 0L)
        assertNull(recovery.onDisconnected(1, bindingDead = false, foreground = false))
        assertTrue(recovery.isExhausted(1))

        // Returning to foreground resets the budget and recovers the slot.
        val plan = recovery.onForeground(prioritize = 1, nowMs = 30_000L)
        assertFalse(recovery.isExhausted(1))
        assertEquals(listOf(1), plan.recoverNow)
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 30_000L))
    }

    @Test
    fun tabSelectionDebouncesInFlightRecoveryAndResetsExhaustedBudget() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)

        assertEquals(500L, recovery.onDisconnected(1, bindingDead = true, foreground = true))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 2_000L))
        // Repeated tap within 2 s while attempt is in flight is debounced.
        assertFalse(recovery.onTabSelected(1, foreground = true, nowMs = 3_500L))

        // Exhaust the remaining two attempts.
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 5_000L))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 10_000L))
        assertNull(recovery.onDisconnected(1, bindingDead = true, foreground = true))

        // Tapping after debounce while foregrounded gives a fresh shot.
        assertFalse(recovery.onTabSelected(1, foreground = false, nowMs = 15_000L))
        assertTrue(recovery.onTabSelected(1, foreground = true, nowMs = 15_000L))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 15_000L))

        // Exhaust again, then foreground return resets it too.
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 20_000L))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 25_000L))
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 30_000L))

        val plan = recovery.onForeground(prioritize = 1, nowMs = 35_000L)
        assertEquals(listOf(1), plan.recoverNow)
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 35_000L))
    }

    @Test
    fun attachRetriesUseSlowerCapAfterTimeoutAndResetOnSuccessDisconnectOrTabSelect() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)
        // Never-connected slot suppresses attach retries.
        assertNull(recovery.onAttachFailed(1, timedOut = false, foreground = true))

        recovery.onConnected(1, 0L)
        recovery.onEngineReady(1)
        assertNull(recovery.onAttachFailed(1, timedOut = false, foreground = false))
        assertEquals(500L, recovery.onAttachFailed(1, timedOut = false, foreground = true))
        assertEquals(1_500L, recovery.onAttachFailed(1, timedOut = false, foreground = true))
        assertEquals(3_000L, recovery.onAttachFailed(1, timedOut = false, foreground = true))
        assertNull(recovery.onAttachFailed(1, timedOut = false, foreground = true))

        // Timeout schedule uses longer backoff and fewer retries (2_000, 4_000 -> null).
        recovery.onAttachSucceeded(1)
        assertEquals(2_000L, recovery.onAttachFailed(1, timedOut = true, foreground = true))
        assertEquals(4_000L, recovery.onAttachFailed(1, timedOut = true, foreground = true))
        assertNull(recovery.onAttachFailed(1, timedOut = true, foreground = true))

        // Tapping the tab resets attach retry budget.
        assertFalse(recovery.onTabSelected(1, foreground = true, nowMs = 5_000L))
        assertEquals(500L, recovery.onAttachFailed(1, timedOut = false, foreground = true))

        // While disconnected, attach retries are suppressed.
        assertEquals(2_000L, recovery.onDisconnected(1, bindingDead = false, foreground = true))
        assertNull(recovery.onAttachFailed(1, timedOut = false, foreground = true))
    }

    @Test
    fun closedSlotIgnoresDisconnectAndAttachCallbacks() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 1_000L)
        recovery.onStopSlot(1)

        assertFalse(recovery.isOpen(1))
        assertNull(recovery.onDisconnected(1, bindingDead = true, foreground = true))
        assertNull(recovery.onAttachFailed(1, timedOut = false, foreground = true))
        assertFalse(recovery.onTabSelected(1, foreground = true, nowMs = 10_000L))
        assertEquals(emptyList<Int>(), recovery.onForeground(prioritize = 1, nowMs = 10_000L).recoverNow)
    }

    @Test
    fun boundSlotIsAskedAgainUntilItsEngineIsUpAndNeverRestartedForBeingSlow() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 0L)
        assertEquals(emptyList<Int>(), recovery.unready())
        assertNull(recovery.waitedForEngine(1, 5_000L))

        recovery.onConnected(1, nowMs = 1_000L)
        assertEquals(listOf(1), recovery.unready())
        assertEquals(0L, recovery.waitedForEngine(1, 1_000L))

        // Waiting 120 s for another tab's scripts update, then downloading: still only asked.
        assertEquals(200_000L, recovery.waitedForEngine(1, 201_000L))
        assertFalse(recovery.isDisconnected(1))
        assertFalse(recovery.hasGivenUp(1, 201_000L))
        assertFalse(recovery.onTabSelected(1, foreground = true, nowMs = 201_000L))
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 201_000L))

        // Back from the background, where its process may have been frozen: timed from now.
        assertEquals(emptyList<Int>(), recovery.onForeground(1, nowMs = 500_000L).recoverNow)
        assertEquals(10_000L, recovery.waitedForEngine(1, 510_000L))

        recovery.onEngineReady(1)
        assertEquals(emptyList<Int>(), recovery.unready())
        assertNull(recovery.waitedForEngine(1, 510_000L))
    }

    @Test
    fun givesUpOnceTheLastAttemptHadItsTimeOrFailed() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 0L)
        assertEquals(500L, recovery.onDisconnected(1, bindingDead = true, foreground = true))
        for (now in listOf(1_000L, 10_000L, 20_000L)) {
            assertFalse(recovery.hasGivenUp(1, now))
            assertTrue(recovery.takeRecoveryAttempt(1, now))
        }
        // The last is under way.
        assertTrue(recovery.isExhausted(1))
        assertFalse(recovery.hasGivenUp(1, 25_999L))
        assertTrue(recovery.hasGivenUp(1, 26_000L))

        // It connects late, and its engine ends: known at once.
        recovery.onConnected(1, nowMs = 27_000L)
        assertFalse(recovery.hasGivenUp(1, 27_000L))
        assertNull(recovery.onDisconnected(1, bindingDead = false, foreground = true))
        assertTrue(recovery.hasGivenUp(1, 27_001L))
    }

    @Test
    fun tryAgainStartsAnewWithEveryAttempt() {
        val recovery = SlotRecovery()
        recovery.onStartSlot(1, nowMs = 0L)
        // One that's bound, but whose engine never says it's up.
        recovery.onConnected(1, nowMs = 0L)
        assertNull(recovery.onRetry(1, foreground = false))
        assertEquals(500L, recovery.onRetry(1, foreground = true))
        assertTrue(recovery.isDisconnected(1))
        assertEquals(emptyList<Int>(), recovery.unready())
        repeat(3) { assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 1_000L)) }
        assertFalse(recovery.takeRecoveryAttempt(1, nowMs = 1_000L))

        // One that gave up.
        assertTrue(recovery.hasGivenUp(1, 7_000L))
        assertEquals(500L, recovery.onRetry(1, foreground = true))
        assertFalse(recovery.hasGivenUp(1, 7_000L))
        assertTrue(recovery.takeRecoveryAttempt(1, nowMs = 7_500L))

        // A closed tab stays closed.
        recovery.onStopSlot(1)
        assertNull(recovery.onRetry(1, foreground = true))
    }
}
