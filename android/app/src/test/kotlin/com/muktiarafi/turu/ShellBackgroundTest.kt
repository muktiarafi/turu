package com.muktiarafi.turu

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URI
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread

/** Unit tests for the Android shell's background-CPU guards (`TURU-ANDROID-D`, `TURU-ANDROID-17`). */
class ShellBackgroundTest {
    @After
    fun restoreShown() {
        ModelClient.setShown(true)
    }

    @Test
    fun overlayHidesWhenActivityIsStoppedEvenAfterDetach() {
        // Activity stopped + slot detached (`attached == null`, `target == 1`): must stay hidden so
        // the indeterminate ProgressBar never animates in the background.
        assertFalse(
            shouldShowOverlay(
                activityStarted = false,
                target = 1,
                attached = null,
                ready = emptySet(),
            ),
        )
        assertFalse(
            shouldShowOverlay(
                activityStarted = false,
                target = 1,
                attached = 1,
                ready = emptySet(),
            ),
        )
        // Started with no tabs open: hidden.
        assertFalse(
            shouldShowOverlay(
                activityStarted = true,
                target = 0,
                attached = null,
                ready = emptySet(),
            ),
        )
        // Started with targeted tab not yet attached or not yet ready: visible.
        assertTrue(
            shouldShowOverlay(
                activityStarted = true,
                target = 1,
                attached = null,
                ready = emptySet(),
            ),
        )
        assertTrue(
            shouldShowOverlay(
                activityStarted = true,
                target = 1,
                attached = 1,
                ready = emptySet(),
            ),
        )
        // Started with an attached, ready slot drawing (including during a tab switch handover): hidden.
        assertFalse(
            shouldShowOverlay(
                activityStarted = true,
                target = 1,
                attached = 1,
                ready = setOf(1),
            ),
        )
        assertFalse(
            shouldShowOverlay(
                activityStarted = true,
                target = 2,
                attached = 1,
                ready = setOf(1),
            ),
        )
    }

    @Test
    fun overlaySaysWhenATabIsSlowOrCouldNotStart() {
        fun state(attached: Int? = null, ready: Set<Int> = emptySet(), gaveUp: Boolean = false, waitedMs: Long? = null, started: Boolean = true, covered: Boolean = false, unshown: Boolean = false) =
            tabOverlayState(started, target = 1, attached = attached, ready = ready, gaveUp = gaveUp, waitedMs = waitedMs, covered = covered, unshown = unshown)

        assertEquals(TabOverlayState.STARTING, state())
        assertEquals(TabOverlayState.STARTING, state(attached = 1, waitedMs = 200_000L))
        assertEquals(TabOverlayState.SLOW, state(attached = 1, waitedMs = 300_000L))
        assertEquals(TabOverlayState.FAILED, state(gaveUp = true))
        assertEquals(TabOverlayState.HIDDEN, state(attached = 1, ready = setOf(1)))
        assertEquals(TabOverlayState.HIDDEN, state(gaveUp = true, started = false))
        // The headless cockpit says that its tab is starting; not that it's slow, or failed.
        assertEquals(TabOverlayState.HIDDEN, state(covered = true))
        assertEquals(TabOverlayState.SLOW, state(covered = true, waitedMs = 300_000L))
        assertEquals(TabOverlayState.FAILED, state(covered = true, gaveUp = true))
        // It's up, but couldn't draw: said once it's past its tries, and not over the cockpit.
        assertEquals(TabOverlayState.UNSHOWN, state(ready = setOf(1), unshown = true))
        assertEquals(TabOverlayState.HIDDEN, state(ready = setOf(1), unshown = true, covered = true))
        assertEquals(TabOverlayState.HIDDEN, state(ready = setOf(1), attached = 1))
        assertEquals(TabOverlayState.STARTING, state(unshown = true))
    }

    @Test
    fun pendingTabsGateAppliesInForegroundAndCoalescesInBackground() {
        val gate = PendingTabsGate<String>()

        // Foreground passes through immediately.
        assertEquals("t1", gate.onTabs("t1"))
        assertNull(gate.onForeground(true))

        // Background defers and keeps only the latest snapshot.
        assertNull(gate.onForeground(false))
        assertNull(gate.onTabs("bg-1"))
        assertNull(gate.onTabs("bg-2"))
        assertNull(gate.onTabs("bg-3"))
        // Repeated background call does not discard pending snapshot.
        assertNull(gate.onForeground(false))

        // Returning to foreground flushes only the latest snapshot once.
        assertEquals("bg-3", gate.onForeground(true))
        assertNull(gate.onForeground(true))

        // Foreground again passes through immediately, and empty background round-trip flushes null.
        assertEquals("t2", gate.onTabs("t2"))
        assertNull(gate.onForeground(false))
        assertNull(gate.onForeground(true))
    }

    @Test
    fun modelClientDisconnectAsyncRunsOffCallerThreadAndContinuesPastErrors() {
        val callerThread = Thread.currentThread()
        val latch = CountDownLatch(2)
        val thread1 = AtomicReference<Thread>()
        val thread2 = AtomicReference<Thread>()

        class FakeConnection(private val onDisconnect: () -> Unit) :
            HttpURLConnection(URI.create("http://127.0.0.1:1").toURL()) {
            override fun disconnect() = onDisconnect()
            override fun usingProxy(): Boolean = false
            override fun connect() {}
        }

        val first = FakeConnection {
            thread1.set(Thread.currentThread())
            latch.countDown()
            error("simulated disconnect failure")
        }
        val second = FakeConnection {
            thread2.set(Thread.currentThread())
            latch.countDown()
        }

        // Empty list is a safe no-op.
        ModelClient.disconnectAsync(emptyList())

        ModelClient.disconnectAsync(listOf(first, second))
        assertTrue("Expected both connections to disconnect promptly", latch.await(5, TimeUnit.SECONDS))
        assertNotEquals("disconnect() must not run on caller/main thread", callerThread, thread1.get())
        assertNotEquals("disconnect() must not run on caller/main thread", callerThread, thread2.get())
        assertEquals("Turu Model Close", thread1.get().name)
        assertEquals("Turu Model Close", thread2.get().name)
    }

    @Test
    fun modelClientPausesSseOnHideResumesOnShowAndIgnoresPostStopCalls() {
        val firstConnected = CountDownLatch(1)
        val firstClosed = CountDownLatch(1)
        val secondConnected = CountDownLatch(1)
        val resumed = CountDownLatch(1)
        val connections = AtomicInteger(0)

        ServerSocket(0, 4, InetAddress.getLoopbackAddress()).use { server ->
            val serverThread = thread(name = "Test SSE Server") {
                try {
                    repeat(2) { idx ->
                        val socket = server.accept()
                        connections.incrementAndGet()
                        thread(name = "Test SSE Handler $idx") {
                            socket.use { s ->
                                val reader = BufferedReader(InputStreamReader(s.getInputStream()))
                                // Drain request headers.
                                while (true) {
                                    val line = reader.readLine() ?: break
                                    if (line.isEmpty()) break
                                }
                                val out = s.getOutputStream()
                                out.write("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: ok\n\n".toByteArray())
                                out.flush()
                                if (idx == 0) {
                                    firstConnected.countDown()
                                    // Wait until the client disconnects when setShown(false) runs.
                                    while (s.getInputStream().read() != -1) {
                                        // drain
                                    }
                                    firstClosed.countDown()
                                } else {
                                    secondConnected.countDown()
                                    while (s.getInputStream().read() != -1) {
                                        // drain until stop()
                                    }
                                }
                            }
                        }
                    }
                } catch (_: Exception) {
                    // Server closed at end of test.
                }
            }

            val client = ModelClient(
                api = "127.0.0.1:${server.localPort}",
                token = "test-token",
                models = emptyList(),
                logs = emptyList(),
                onView = { _, _ -> },
                onLog = { _, _, _ -> },
                onResume = { resumed.countDown() },
                postToMain = { it.run() },
            )
            try {
                ModelClient.setShown(true)
                client.start()
                assertTrue("Client should connect to /events", firstConnected.await(5, TimeUnit.SECONDS))

                // Hiding the app must disconnect the live SSE stream promptly off-thread.
                ModelClient.setShown(false)
                assertFalse(ModelClient.isShown())
                assertTrue("setShown(false) must disconnect active SSE socket", firstClosed.await(5, TimeUnit.SECONDS))

                // readLog while hidden must be a no-op.
                var logCalled = false
                client.readLog("script", 0) { logCalled = true }
                assertFalse(logCalled)

                // Showing again must invoke onResume and reconnect /events.
                ModelClient.setShown(true)
                assertTrue(ModelClient.isShown())
                assertTrue("setShown(true) must invoke onResume", resumed.await(5, TimeUnit.SECONDS))
                assertTrue("setShown(true) must reconnect /events", secondConnected.await(5, TimeUnit.SECONDS))
                assertEquals(2, connections.get())
            } finally {
                client.stop()
                // Post-stop calls must not throw RejectedExecutionException.
                client.readLog("script", 0) {}
                client.call("/login") {}
            }

            // Calling start() on an already-stopped client must be a no-op (no connection).
            val stoppedFirst = ModelClient(
                api = "127.0.0.1:${server.localPort}",
                token = "test-token",
                models = emptyList(),
                logs = emptyList(),
                onView = { _, _ -> },
                onLog = { _, _, _ -> },
                postToMain = { it.run() },
            )
            stoppedFirst.stop()
            stoppedFirst.start()
            assertEquals(2, connections.get())

            server.close()
            serverThread.join(2_000)
        }
    }
}
