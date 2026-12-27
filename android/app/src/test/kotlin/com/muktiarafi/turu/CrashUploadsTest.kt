package com.muktiarafi.turu

import io.sentry.Hint
import io.sentry.SentryEvent
import io.sentry.SentryLevel
import io.sentry.hints.AbnormalExit
import io.sentry.hints.NativeCrashExit
import io.sentry.protocol.Mechanism
import io.sentry.protocol.Message
import io.sentry.protocol.SentryException
import io.sentry.util.HintUtils
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.util.Date
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

class CrashUploadsTest {
    @get:Rule
    val temp = TemporaryFolder()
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

    @Test
    fun cacheDirIsolatesEachProcessAndSanitizesNames() {
        val base = File("/tmp/cache")
        assertEquals(File("/tmp/cache/sentry/main"), CrashUploads.cacheDir(base, "main"))
        assertEquals(File("/tmp/cache/sentry/c1"), CrashUploads.cacheDir(base, "c1"))
        assertEquals("main", CrashUploads.cacheDirName(""))
        assertEquals("main", CrashUploads.cacheDirName(".."))
        assertEquals("a_b", CrashUploads.cacheDirName("a/b"))
    }

    @Test
    fun processTagHandlesMainSlotAndEmptySuffix() {
        assertEquals("main", CrashUploads.processTag("com.muktiarafi.turu"))
        assertEquals("c1", CrashUploads.processTag("com.muktiarafi.turu:c1"))
        assertEquals("main", CrashUploads.processTag("com.muktiarafi.turu:"))
    }

    @Test
    fun tombstoneProcessTagExtractsCrashedProcessOnlyForOwnPackage() {
        val pkg = "com.muktiarafi.turu"
        assertEquals(
            "c1",
            CrashUploads.tombstoneProcessTag(
                "Fatal signal SIGSEGV (11), SEGV_MAPERR (1), pid = 22194 (com.muktiarafi.turu:c1)",
                pkg,
            ),
        )
        assertEquals(
            "main",
            CrashUploads.tombstoneProcessTag(
                "Fatal signal SIGSEGV (11), SEGV_MAPERR (1), pid = 1234 (com.muktiarafi.turu)",
                pkg,
            ),
        )
        assertNull(
            CrashUploads.tombstoneProcessTag(
                "Fatal signal SIGSEGV (11), SEGV_MAPERR (1), pid = 1234 (com.muktiarafi.turu.other:c1)",
                pkg,
            ),
        )
        assertNull(CrashUploads.tombstoneProcessTag("no process name here", pkg))
        assertNull(CrashUploads.tombstoneProcessTag(null, pkg))
    }

    @Test
    fun buildExitEventSetsEventTagsFingerprintAndLevelDirectly() {
        val benignWindow = CrashUploads.buildExitEvent(
            reason = "OTHER",
            summary = "The system closed Turu's window ([TOO MANY EMPTY PROCS] too many empty)",
            process = "com.muktiarafi.turu",
            kind = CrashReports.ExitKind.WINDOW_ALONE,
            tabProcesses = "2 before",
            tabLogs = 2,
        )
        assertEquals(SentryLevel.INFO, benignWindow.level)
        assertEquals(listOf("android-exit", "OTHER", "window-alone"), benignWindow.fingerprints)
        assertEquals("OTHER", benignWindow.getTag("exit_reason"))
        assertEquals("main", benignWindow.getTag("process"))
        assertEquals("yes", benignWindow.getTag("window_alone"))
        assertEquals("2 before", benignWindow.getTag("tab_processes"))
        assertEquals("2", benignWindow.getTag("tab_logs"))
        assertEquals(
            "The system closed Turu's window ([TOO MANY EMPTY PROCS] too many empty)",
            benignWindow.message?.formatted,
        )

        val cpuWindow = CrashUploads.buildExitEvent(
            reason = "EXCESSIVE_RESOURCE_USAGE",
            summary = "Android closed Turu's window for using too much CPU in the background",
            process = "com.muktiarafi.turu",
            kind = CrashReports.ExitKind.WINDOW_ALONE,
        )
        assertEquals(SentryLevel.WARNING, cpuWindow.level)
        assertEquals(listOf("android-exit", "EXCESSIVE_RESOURCE_USAGE", "window-alone"), cpuWindow.fingerprints)

        val idle = CrashUploads.buildExitEvent(
            reason = "LOW_MEMORY",
            summary = "Android cleared Turu from the background while nothing ran in it",
            process = "com.muktiarafi.turu",
            kind = CrashReports.ExitKind.IDLE,
        )
        assertEquals(SentryLevel.INFO, idle.level)
        assertEquals("yes", idle.getTag("idle"))
        assertEquals(listOf("android-exit", "LOW_MEMORY", "idle"), idle.fingerprints)

        val running = CrashUploads.buildExitEvent(
            reason = "LOW_MEMORY",
            summary = "Android closed Turu because the phone ran low on memory",
            tabs = 1 to 2,
            process = "com.muktiarafi.turu:c2",
            kind = CrashReports.ExitKind.RUNNING,
        )
        assertEquals(SentryLevel.WARNING, running.level)
        assertEquals("c2", running.getTag("process"))
        assertEquals("1", running.getTag("tabs"))
        assertEquals("2", running.getTag("tabs_most"))
        assertEquals(listOf("android-exit", "LOW_MEMORY"), running.fingerprints)

        val windowLowMem = CrashUploads.buildExitEvent(
            reason = "LOW_MEMORY",
            summary = "Android closed Turu's window because the phone ran low on memory",
            process = null,
            kind = CrashReports.ExitKind.WINDOW_ALONE,
        )
        assertEquals(SentryLevel.INFO, windowLowMem.level)
        assertNull(windowLowMem.getTag("process"))
        assertEquals("yes", windowLowMem.getTag("window_alone"))

        // REASON_SIGNALED native crash signals split from OS kills into per-signal ERROR issues.
        val sigabrt = CrashUploads.buildExitEvent(
            reason = "SIGNALED",
            summary = "Turu crashed: native code aborted (signal 6)",
            process = "com.muktiarafi.turu:c1",
            kind = CrashReports.ExitKind.RUNNING,
            signal = 6,
        )
        assertEquals(SentryLevel.ERROR, sigabrt.level)
        assertEquals("6", sigabrt.getTag("signal"))
        assertEquals("yes", sigabrt.getTag("native_crash"))
        assertEquals(listOf("android-exit", "SIGNALED", "native-crash", "signal-6"), sigabrt.fingerprints)

        val sigsegv = CrashUploads.buildExitEvent(
            reason = "SIGNALED",
            summary = "Turu crashed in native code (signal 11)",
            process = "com.muktiarafi.turu:c1",
            kind = CrashReports.ExitKind.RUNNING,
            signal = 11,
        )
        assertEquals(SentryLevel.ERROR, sigsegv.level)
        assertEquals("11", sigsegv.getTag("signal"))
        assertEquals("yes", sigsegv.getTag("native_crash"))
        assertEquals(listOf("android-exit", "SIGNALED", "native-crash", "signal-11"), sigsegv.fingerprints)

        val sigkill = CrashUploads.buildExitEvent(
            reason = "SIGNALED",
            summary = "The system killed Turu (signal 9)",
            process = "com.muktiarafi.turu:c1",
            kind = CrashReports.ExitKind.RUNNING,
            signal = 9,
        )
        assertEquals(SentryLevel.WARNING, sigkill.level)
        assertEquals("9", sigkill.getTag("signal"))
        assertNull(sigkill.getTag("native_crash"))
        assertEquals(listOf("android-exit", "SIGNALED"), sigkill.fingerprints)
    }

    @Test
    fun buildDiagnosticEventTrimsNoteCapsLengthAndSetsOptionalTabMode() {
        val withNote = CrashUploads.buildDiagnosticEvent(
            title = "User report: lag",
            cleanNote = "x".repeat(600),
            tabMode = "protocol",
        )
        assertEquals(SentryLevel.INFO, withNote.level)
        assertEquals("yes", withNote.getTag("user_report"))
        assertEquals("protocol", withNote.getTag("tab_mode"))
        assertEquals(listOf("user-report"), withNote.fingerprints)
        assertEquals(500, (withNote.getExtra("note") as String).length)

        val noNote = CrashUploads.buildDiagnosticEvent(
            title = "User diagnostic report",
            cleanNote = "",
            tabMode = null,
        )
        assertNull(noNote.getTag("tab_mode"))
        assertNull(noNote.getExtra("note"))
    }

    @Test
    fun prepareBeforeSendDefersRecentOtherProcessTombstoneThenFallsBackAfterGrace() {
        val exitsFile = File(temp.newFolder("files-defer"), "sentry-exits.txt")
        val ts = 1_798_039_916_304L

        fun tombstoneFromExceptionValue(): SentryEvent = SentryEvent(Date(ts)).apply {
            // Leave event.message null to verify extraction from SentryException.value as well.
            exceptions = listOf(
                SentryException().apply {
                    value = "Fatal signal SIGSEGV (11), SEGV_MAPERR (1), pid = 5854 (com.muktiarafi.turu:c2)"
                    mechanism = Mechanism().apply { type = "Tombstone" }
                },
            )
        }

        // `main` sees `:c2`'s crash 5 s later: must defer without claiming `sentry-exits.txt`
        // and mark capture failed so Sentry leaves the exit unmarked for retry.
        val deferHint = Hint()
        val deferred = CrashUploads.prepareBeforeSend(
            exitsFile = exitsFile,
            event = tombstoneFromExceptionValue(),
            hint = deferHint,
            currentProcTag = "main",
            packageName = "com.muktiarafi.turu",
            nowMs = ts + 5_000L,
        )
        assertNull(deferred)
        assertTrue("Deferred exit must set captureFailed on hint", HintUtils.isCaptureFailed(deferHint))
        assertFalse("Deferred exit must not claim sentry-exits.txt", exitsFile.exists())

        // `:c2` itself starts 6 s later: must upload immediately with its own process tag and claim dedup.
        val ownHint = HintUtils.createWithTypeCheckHint(NativeCrashExit { ts })
        val ownEvent = tombstoneFromExceptionValue().apply {
            // Simulate TombstoneMerged carrying a slightly earlier NDK signal-handler timestamp.
            timestamp = Date(ts - 1500L)
            exceptions!![0].mechanism!!.type = "TombstoneMerged"
        }
        val uploadedByOwner = CrashUploads.prepareBeforeSend(
            exitsFile = exitsFile,
            event = ownEvent,
            hint = ownHint,
            currentProcTag = "c2",
            packageName = "com.muktiarafi.turu",
            nowMs = ts + 6_000L,
        )
        assertNotNull(uploadedByOwner)
        assertEquals("c2", uploadedByOwner!!.getTag("process"))

        // After the grace window, `main` sees the same tombstone: must be dropped by dedup using the hint timestamp.
        val afterGraceHint = HintUtils.createWithTypeCheckHint(NativeCrashExit { ts })
        val duplicate = CrashUploads.prepareBeforeSend(
            exitsFile = exitsFile,
            event = tombstoneFromExceptionValue(),
            hint = afterGraceHint,
            currentProcTag = "main",
            packageName = "com.muktiarafi.turu",
            nowMs = ts + CrashUploads.OTHER_PROCESS_GRACE_MS + 1_000L,
        )
        assertNull(duplicate)
        assertFalse("Dedup drop must not set captureFailed", HintUtils.isCaptureFailed(afterGraceHint))

        // If a different crashed slot never restarts, `main` uploads it after the grace window with the crashed tag.
        val abandonedTs = ts + 50_000L
        val abandoned = SentryEvent(Date(abandonedTs)).apply {
            message = Message().apply {
                formatted = "Fatal signal SIGSEGV (11), SEGV_MAPERR (1), pid = 9999 (com.muktiarafi.turu:c3)"
            }
            exceptions = listOf(
                SentryException().apply {
                    mechanism = Mechanism().apply { type = "Tombstone" }
                },
            )
        }
        val fallback = CrashUploads.prepareBeforeSend(
            exitsFile = exitsFile,
            event = abandoned,
            hint = Hint(),
            currentProcTag = "main",
            packageName = "com.muktiarafi.turu",
            nowMs = abandonedTs + CrashUploads.OTHER_PROCESS_GRACE_MS,
        )
        assertNotNull(fallback)
        assertEquals("c3", fallback!!.getTag("process"))
    }

    @Test
    fun prepareBeforeSendHandlesAnrLookupMultiExceptionAndColdCacheBackfill() {
        val exitsFile = File(temp.newFolder("files-anr"), "sentry-exits.txt")
        val ts = 1_798_040_000_000L

        // Multi-exception event where first exception is generic and second is AppExitInfo (ANR).
        val anrEvent = SentryEvent(Date(ts)).apply {
            exceptions = listOf(
                SentryException().apply { mechanism = Mechanism().apply { type = "generic" } },
                SentryException().apply { mechanism = Mechanism().apply { type = "AppExitInfo" } },
            )
        }
        val anrHint = HintUtils.createWithTypeCheckHint(
            object : AbnormalExit {
                override fun mechanism() = "anr_background"
                override fun ignoreCurrentThread() = false
                override fun timestamp() = ts
            },
        )
        // Cold cache (no process tag yet) + lookup resolves ANR to `:c1` after grace window.
        val result = CrashUploads.prepareBeforeSend(
            exitsFile = exitsFile,
            event = anrEvent,
            hint = anrHint,
            currentProcTag = "main",
            packageName = "com.muktiarafi.turu",
            lookupExitProcess = { kind, at -> if (kind == "anr" && at == ts) "c1" else null },
            nowMs = ts + CrashUploads.OTHER_PROCESS_GRACE_MS,
        )
        assertNotNull(result)
        assertEquals("c1", result!!.getTag("process"))

        // Second attempt for the same ANR is deduplicated.
        assertNull(
            CrashUploads.prepareBeforeSend(
                exitsFile = exitsFile,
                event = anrEvent,
                hint = anrHint,
                currentProcTag = "c1",
                packageName = "com.muktiarafi.turu",
                nowMs = ts + CrashUploads.OTHER_PROCESS_GRACE_MS,
            ),
        )

        // Regular event with missing process tag gets backfilled.
        val regular = CrashUploads.buildMessageEvent("hello", SentryLevel.INFO, listOf("fp"))
        val kept = CrashUploads.prepareBeforeSend(
            exitsFile = exitsFile,
            event = regular,
            hint = Hint(),
            currentProcTag = "main",
            packageName = "com.muktiarafi.turu",
        )
        assertNotNull(kept)
        assertEquals("main", kept!!.getTag("process"))
    }

    @Test
    fun firstToSendStripsLegacyNulBytesHandlesNullTimestampAndCapsHistory() {
        val dir = temp.newFolder("files-nul")
        val exitsFile = File(dir, "sentry-exits.txt")
        val legacyTs = 1_798_039_916_304L
        // Simulate pre-fix file containing leading NUL bytes from setLength(0) without seek(0).
        exitsFile.writeBytes(byteArrayOf(0, 0, 0) + "tombstone $legacyTs\n".toByteArray(Charsets.UTF_8))

        // Must recognize the NUL-prefixed entry as already sent.
        assertFalse(CrashUploads.firstToSend(exitsFile, "tombstone", legacyTs))

        // Null timestamp passes through without touching the file.
        assertTrue(CrashUploads.firstToSend(exitsFile, "tombstone", null))

        // Adding a new entry cleans the NUL bytes atomically and leaves no temp file.
        val nextTs = legacyTs + 1000L
        assertTrue(CrashUploads.firstToSend(exitsFile, "anr", nextTs))
        assertFalse("sentry-exits.txt must not contain NUL bytes", exitsFile.readBytes().contains(0))
        assertFalse("Temp file must not remain", File(dir, ".tmp-sentry-exits.txt").exists())
        assertEquals(listOf("tombstone $legacyTs", "anr $nextTs"), exitsFile.readLines())

        // Verify KEEP_EXITS (64) cap evicts oldest entries.
        for (i in 1..70) {
            assertTrue(CrashUploads.firstToSend(exitsFile, "tombstone", nextTs + i))
        }
        val lines = exitsFile.readLines()
        assertEquals(64, lines.size)
        assertEquals("tombstone ${nextTs + 7}", lines.first())
        assertEquals("tombstone ${nextTs + 70}", lines.last())
    }

    @Test
    fun parseConsentHandlesRealSettingsShapes() {
        assertTrue(CrashUploads.parseConsent("""{"sendCrashReports":true,"other":123}"""))
        assertFalse(CrashUploads.parseConsent("""{"sendCrashReports":false}"""))
        // Default AppSettings serializes Option<bool>::None as null.
        assertFalse(CrashUploads.parseConsent("""{"sendCrashReports":null,"tabLimit":4}"""))
        assertFalse(CrashUploads.parseConsent("""{"tabLimit":4}"""))
        assertFalse(CrashUploads.parseConsent("""{}"""))
        assertFalse(CrashUploads.parseConsent("not json"))
    }
}
