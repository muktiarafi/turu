package com.muktiarafi.turu.shared

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

class CrashUploadsTest {
    @Test
    fun reconcileConsentNoOpsWhenAlreadyInSync() {
        val applied = AtomicInteger(0)
        val posted = AtomicInteger(0)

        assertFalse(
            CrashUploads.reconcileConsent(
                want = false,
                isStarted = { false },
                onMainThread = false,
                apply = { applied.incrementAndGet() },
                postToMain = { posted.incrementAndGet(); true },
            ),
        )
        assertTrue(
            CrashUploads.reconcileConsent(
                want = true,
                isStarted = { true },
                onMainThread = true,
                apply = { applied.incrementAndGet() },
                postToMain = { posted.incrementAndGet(); true },
            ),
        )

        assertEquals(0, applied.get())
        assertEquals(0, posted.get())
    }

    @Test
    fun reconcileConsentAppliesDirectlyOnMainThread() {
        val started = AtomicBoolean(false)
        var posted = false

        val allowed = CrashUploads.reconcileConsent(
            want = true,
            isStarted = { started.get() },
            onMainThread = true,
            apply = { started.set(it) },
            postToMain = { posted = true; true },
        )

        assertTrue(allowed)
        assertTrue(started.get())
        assertFalse(posted)
    }

    @Test
    fun reconcileConsentWaitsForMainThreadToggleFromBackground() {
        val started = AtomicBoolean(false)

        val enabled = CrashUploads.reconcileConsent(
            want = true,
            isStarted = { started.get() },
            onMainThread = false,
            apply = { started.set(it) },
            postToMain = { runnable ->
                thread {
                    Thread.sleep(20)
                    runnable.run()
                }
                true
            },
        )
        assertTrue(enabled)
        assertTrue(started.get())

        val disabled = CrashUploads.reconcileConsent(
            want = false,
            isStarted = { started.get() },
            onMainThread = false,
            apply = { started.set(it) },
            postToMain = { runnable ->
                thread {
                    Thread.sleep(20)
                    runnable.run()
                }
                true
            },
        )
        assertFalse(disabled)
        assertFalse(started.get())
    }

    @Test
    fun reconcileConsentFailsClosedOnTimeoutWhenDisablingOrEnabling() {
        val release = CountDownLatch(1)
        try {
            // Disabling times out while Sentry is still started: must refuse (fail closed).
            val allowedAfterDisableTimeout = CrashUploads.reconcileConsent(
                want = false,
                isStarted = { true },
                onMainThread = false,
                apply = { release.await() },
                postToMain = { runnable ->
                    thread { runnable.run() }
                    true
                },
                timeoutMs = 30L,
            )
            assertFalse(allowedAfterDisableTimeout)

            // Enabling times out before Sentry starts: must refuse.
            val allowedAfterEnableTimeout = CrashUploads.reconcileConsent(
                want = true,
                isStarted = { false },
                onMainThread = false,
                apply = { release.await() },
                postToMain = { runnable ->
                    thread { runnable.run() }
                    true
                },
                timeoutMs = 30L,
            )
            assertFalse(allowedAfterEnableTimeout)
        } finally {
            release.countDown()
        }
    }

    @Test
    fun reconcileConsentRefusesWhenMainPostFailsOrInitFails() {
        var applied = false
        assertFalse(
            CrashUploads.reconcileConsent(
                want = true,
                isStarted = { false },
                onMainThread = false,
                apply = { applied = true },
                postToMain = { false },
            ),
        )
        assertFalse(applied)

        // Init caught an exception internally and left started=false: must refuse.
        val ran = AtomicBoolean(false)
        assertFalse(
            CrashUploads.reconcileConsent(
                want = true,
                isStarted = { false },
                onMainThread = false,
                apply = { ran.set(true) },
                postToMain = { runnable ->
                    thread { runnable.run() }
                    true
                },
            ),
        )
        assertTrue(ran.get())
    }
}
