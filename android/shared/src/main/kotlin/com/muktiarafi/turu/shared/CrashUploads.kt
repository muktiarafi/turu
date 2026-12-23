package com.muktiarafi.turu.shared

import android.app.Application
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Build
import androidx.core.content.pm.PackageInfoCompat
import android.os.Handler
import android.os.Looper
import android.util.Log
import io.sentry.Attachment
import io.sentry.Breadcrumb
import io.sentry.Sentry
import io.sentry.SentryEvent
import io.sentry.SentryLevel
import io.sentry.android.core.SentryAndroid
import io.sentry.protocol.SentryId
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.util.Date
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Crash reports sent to Turu's developers through Sentry, once the user said yes (the question
 * the app asks once, and Options > Application's switch: `sendCrashReports` in `settings.json`).
 * Sentry catches Java and native crashes as they happen, the engine's and (in Turu Mas) AIR's
 * runtime's alike (its NDK part, so a phone that keeps tombstones to itself still reports), reads
 * tombstones and ANRs from Android's exit records, and sends them at the next start. A Rust
 * panic's message goes with the native crash its abort makes ([panicked]); exits Sentry doesn't
 * catch (low memory, a battery saver's kill) go as [CrashReports]' reports ([exit]).
 *
 * Only builds made with a DSN have it ([CrashApp.sentryDsn]: Turu's `SENTRY_DSN`, Turu Mas's
 * `TURU_MAS_SENTRY_DSN`): without one, [available] is false, nothing starts and the question
 * isn't asked. Sentry sends no personal data (`sendDefaultPii` off: no IP address, no account),
 * no screenshots and no logs.
 */
object CrashUploads {
    private const val TAG = "turu"
    private const val SYNC_TIMEOUT_MS = 5_000L
    private val main by lazy { Handler(Looper.getMainLooper()) }
    private val exitsLock = Any()

    @Volatile
    private var context: Context? = null

    /** The app ([start]). */
    @Volatile
    private var app: CrashApp? = null

    @Volatile
    private var started = false

    /** Whether this build can send crash reports (known once [start] ran). */
    fun available(): Boolean = app?.sentryDsn?.isNotEmpty() == true

    /** Starts Sentry for `app` if the user said yes. Once per process, before the engine starts. */
    @Synchronized
    fun start(appContext: Context, app: CrashApp) {
        if (context != null) {
            return
        }
        this.app = app
        val context = appContext.applicationContext
        this.context = context
        if (available() && consented(context)) {
            init(context)
        }
    }

    /** The user's answer, from the app's settings (any thread). */
    fun setEnabled(on: Boolean) {
        main.post { applyEnabled(on) }
    }

    /**
     * Re-reads `sendCrashReports` from `settings.json` and aligns this process's Sentry state
     * (any thread). Used when a new shell starts in an already-running process where [start] is a
     * no-op and settings may have changed while no shell was bound.
     */
    fun syncWithSettings() {
        val ctx = context ?: return
        setEnabled(consented(ctx))
    }

    @Synchronized
    private fun applyEnabled(on: Boolean) {
        val context = context
        if (!available() || context == null) {
            return
        }
        if (on && !started) {
            runCatching { init(context) }
                .onFailure { Log.w(TAG, "Couldn't start crash reports", it) }
        } else if (!on && started) {
            runCatching { Sentry.close() }
                .onFailure { Log.w(TAG, "Couldn't close crash reports", it) }
            started = false
            Log.i(TAG, "Crash reports: off")
        }
    }

    /**
     * Reconciles this process's Sentry state with `sendCrashReports` in `settings.json` before
     * sending a diagnostic report. With process tabs, the setting is toggled in a slot process
     * while diagnostic reports are sent from the shell process; syncing from disk closes any race
     * or missed message in either direction (enabling or disabling). Fails closed unless both
     * `settings.json` consent and Sentry's live state are enabled.
     */
    private fun reconcileWithSettings(): Boolean {
        val ctx = context ?: return false
        return reconcileConsent(
            want = consented(ctx),
            isStarted = { started },
            onMainThread = Looper.myLooper() == Looper.getMainLooper(),
            apply = { applyEnabled(it) },
            postToMain = { main.post(it) },
        )
    }

    internal fun reconcileConsent(
        want: Boolean,
        isStarted: () -> Boolean,
        onMainThread: Boolean,
        apply: (Boolean) -> Unit,
        postToMain: (Runnable) -> Boolean,
        timeoutMs: Long = SYNC_TIMEOUT_MS,
    ): Boolean {
        if (want != isStarted()) {
            if (onMainThread) {
                apply(want)
            } else {
                val latch = CountDownLatch(1)
                val posted = postToMain(
                    Runnable {
                        try {
                            apply(want)
                        } finally {
                            latch.countDown()
                        }
                    },
                )
                if (posted) {
                    try {
                        latch.await(timeoutMs, TimeUnit.MILLISECONDS)
                    } catch (_: InterruptedException) {
                        Thread.currentThread().interrupt()
                    }
                }
            }
        }
        return want && isStarted()
    }

    /**
     * A Rust panic, from the panic hook just before the abort: its message goes with the native
     * crash Sentry records next (the tombstone, when the phone has one, also holds it).
     */
    fun panicked(message: String) {
        if (!started) {
            return
        }
        try {
            val crumb = Breadcrumb()
            crumb.category = "panic"
            crumb.level = SentryLevel.FATAL
            crumb.message = message
            Sentry.addBreadcrumb(crumb)
            Sentry.setExtra("panic", message)
            Sentry.setTag("panic", "yes")
        } catch (_: Throwable) {
            // About to abort anyway.
        }
    }

    /** A warning from the Rust side (ruffle-aqw's GPU warnings), kept for the next crash report. */
    fun breadcrumb(category: String, message: String) {
        if (!started) {
            return
        }
        try {
            val crumb = Breadcrumb()
            crumb.category = category
            crumb.level = SentryLevel.WARNING
            crumb.message = message
            Sentry.addBreadcrumb(crumb)
        } catch (_: Throwable) {
            // Only a breadcrumb.
        }
    }

    /**
     * The GPU dropped the device (out of memory, a driver reset): the app keeps running without a
     * picture. A warning of its own, grouped as one issue whatever the driver's message.
     */
    fun gpuLost(why: String) {
        if (!started) {
            return
        }
        Sentry.captureMessage("The GPU stopped working: $why", SentryLevel.WARNING) { scope ->
            scope.setTag("gpu", "lost")
            scope.fingerprint = listOf("gpu-lost")
        }
    }

    /**
     * The phone reached Android's `SEVERE` thermal status (docs/THERMAL_PROPOSAL.md, M0): how often
     * phones get hot, beside the exits. A warning of its own, grouped as one issue.
     */
    fun phoneHot(summary: String) {
        if (!started) {
            return
        }
        Sentry.captureMessage("The phone got hot: $summary", SentryLevel.WARNING) { scope ->
            scope.setTag("thermal", "severe")
            scope.fingerprint = listOf("phone-hot")
        }
    }

    /**
     * An exit Sentry doesn't catch itself (low memory, a kill), with the app's report attached.
     * `tabs`: the tabs open at the end and the most this run, when the tabs log had them;
     * `process`: the process that ended (Turu's process tabs: `com.muktiarafi.turu:c1` for slot 1);
     * `kind`: whether something ran in it ([CrashReports.ExitKind]); `tabProcesses`: for the
     * window's process, the tabs' processes running as the exit was read, by count ("2 before");
     * `tabLogs`: for the window's process, how many tabs' logs (`memory`/`tabs`) ran on past its exit.
     */
    fun exit(
        reason: String,
        summary: String,
        report: File,
        tabs: Pair<Int, Int>? = null,
        process: String? = null,
        kind: CrashReports.ExitKind = CrashReports.ExitKind.RUNNING,
        tabProcesses: String? = null,
        tabLogs: Int? = null,
    ) {
        if (!started) {
            return
        }
        // Nothing ran in an idle process: a record, not a warning.
        val level = if (kind == CrashReports.ExitKind.IDLE) SentryLevel.INFO else SentryLevel.WARNING
        Sentry.captureMessage(summary, level) { scope ->
            scope.setTag("exit_reason", reason)
            // The process that ended, not the one sending this (the scope's own "process" tag).
            process?.let { scope.setTag("process", processTag(it)) }
            tabs?.let { (open, most) ->
                scope.setTag("tabs", open.toString())
                scope.setTag("tabs_most", most.toString())
            }
            // One issue per exit reason: Sentry otherwise groups every exit by this call's stack,
            // and a ColorOS CPU kill, low-memory kills and a start timeout became one issue. The
            // window's process ending alone has its own (the tabs played on): what pausing its pages
            // off screen should shrink (TURU-ANDROID-D's CPU kills, `ModelClient`). So has a process
            // with nothing running, cleared from the background ("empty #9", low memory).
            tabProcesses?.let { scope.setTag("tab_processes", it) }
            tabLogs?.let { scope.setTag("tab_logs", it.toString()) }
            scope.fingerprint = when (kind) {
                CrashReports.ExitKind.WINDOW_ALONE -> {
                    scope.setTag("window_alone", "yes")
                    listOf("android-exit", reason, "window-alone")
                }
                CrashReports.ExitKind.IDLE -> {
                    scope.setTag("idle", "yes")
                    listOf("android-exit", reason, "idle")
                }
                CrashReports.ExitKind.RUNNING -> listOf("android-exit", reason)
            }
            scope.addAttachment(Attachment(report.absolutePath, report.name, "text/plain"))
        }
    }

    /**
     * User-initiated diagnostic report upload (Logs > Report). Must be called off the main thread:
     * Reconciles consent with `settings.json` (waiting up to 5 s for main-thread init/close if
     * out of sync), then sends the diagnostic report and performs a best-effort Sentry flush for
     * up to 5 s (offline devices queue the envelope on disk for retry). Returns the 8-character
     * Sentry event ID prefix on success.
     */
    fun sendDiagnosticReport(
        note: String,
        fileName: String,
        reportBytes: ByteArray,
        tabMode: String? = null,
    ): Result<String> {
        if (!available()) {
            return Result.failure(
                IllegalStateException("This build has no crash reporting server configured. Use Share diagnostic report instead."),
            )
        }
        if (!reconcileWithSettings()) {
            return Result.failure(
                IllegalStateException("Turn on Send Crash Reports in Options > Application, or use Share diagnostic report instead."),
            )
        }
        val cleanNote = note.trim()
        val title = if (cleanNote.isNotEmpty()) {
            "User report: ${cleanNote.take(120)}"
        } else {
            "User diagnostic report"
        }
        return runCatching {
            val id = Sentry.captureMessage(title, SentryLevel.INFO) { scope ->
                scope.setTag("user_report", "yes")
                tabMode?.let { scope.setTag("tab_mode", it) }
                if (cleanNote.isNotEmpty()) {
                    scope.setExtra("note", cleanNote.take(500))
                }
                scope.fingerprint = listOf("user-report")
                scope.addAttachment(Attachment(reportBytes, fileName, "text/plain"))
            }
            if (id == SentryId.EMPTY_ID) {
                error("Sentry rejected the diagnostic report")
            }
            // Best-effort flush: waits up to 5 s for immediate delivery; if offline or slow,
            // Sentry caches the envelope on disk and retries when connectivity returns.
            Sentry.flush(5_000)
            id.toString().take(8).uppercase(Locale.US)
        }
    }

    private fun init(context: Context) {
        val app = app ?: return
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        val code = PackageInfoCompat.getLongVersionCode(info)
        val debug = context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        SentryAndroid.init(context) { options ->
            options.dsn = app.sentryDsn
            // As the engine's version (`turu::VERSION`) and the release workflow's symbols.
            options.release = app.release + "@" + info.versionName
            options.dist = code.toString()
            options.environment = if (debug) "debug" else "release"
            // No IP address and no user data: Sentry's `sendDefaultPii`, off by default, left so.
            options.isAttachScreenshot = false
            options.isAttachViewHierarchy = false
            // Native crashes: the NDK handler as they happen, merged with the tombstone where
            // Android hands it over (Android 12+), the raw tombstone attached.
            options.isEnableNdk = true
            options.isTombstoneEnabled = true
            options.isAttachRawTombstone = true
            // Each of the app's processes reads Android's exit record as it starts: one report per exit.
            options.setBeforeSend { event, _ -> if (firstToSend(context, event)) event else null }
        }
        // Turu's Sentry project takes both apps' reports: this tells them apart.
        app.client?.let { Sentry.setTag("client", it) }
        // Which process crashed: the app's ("main"), or a process tab's slot ("c1" ... "c4").
        Sentry.setTag("process", processTag(processName(context)))
        started = true
        Log.i(TAG, "Crash reports: on")
    }

    /**
     * Whether this process is the first to send `event`, when it's one of Sentry's reports read
     * from Android's exit record (a tombstone, an ANR); any other event is sent. Sentry reads the
     * record in every process as it starts, and remembers the last one sent in its cache folder,
     * which the app's processes share; but it writes that only once the report is stored, so
     * processes starting together (Turu's tabs, started again after a crash) each sent the same
     * tombstone: one crash came 14 times (TURU-ANDROID-7, a tab's process on 0.4.0-beta.3). Here
     * the exit's time is claimed under a lock every process takes, and only the first sends it.
     */
    private fun firstToSend(context: Context, event: SentryEvent): Boolean = synchronized(exitsLock) {
        val mechanism = event.exceptions?.firstNotNullOfOrNull { it.mechanism?.type } ?: return@synchronized true
        val kind = EXIT_MECHANISMS[mechanism] ?: return@synchronized true
        val at = event.timestamp?.time ?: return@synchronized true
        val key = "$kind $at"
        try {
            RandomAccessFile(File(context.filesDir, "sentry-exits.txt"), "rw").use { file ->
                file.channel.lock().use {
                    val sent = generateSequence { file.readLine() }.toMutableList()
                    if (key in sent) {
                        Log.i(TAG, "Crash reports: $kind of ${Date(at)} sent by another process already")
                        return@synchronized false
                    }
                    sent.add(key)
                    file.setLength(0)
                    file.writeBytes(sent.takeLast(KEEP_EXITS).joinToString("\n", postfix = "\n"))
                    true
                }
            }
        } catch (e: IOException) {
            Log.w(TAG, "Couldn't check whether another process sent a report", e)
            true
        }
    }

    /** Sentry's mechanisms for the reports it reads from Android's exit record, by kind. */
    private val EXIT_MECHANISMS = mapOf(
        "Tombstone" to "tombstone",
        "TombstoneMerged" to "tombstone",
        "AppExitInfo" to "anr",
    )

    /** The exits remembered as sent (Android keeps a few per app). */
    private const val KEEP_EXITS = 64

    /** "main" for the app's own process, else the part after its ':' ("c1" for `…turu:c1`). */
    private fun processTag(name: String): String = name.substringAfter(':', "main")

    /** This process's name (`com.muktiarafi.turu`, `com.muktiarafi.turu:c1`). */
    private fun processName(context: Context): String =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            Application.getProcessName()
        } else {
            runCatching { File("/proc/self/cmdline").readText().trimEnd('\u0000') }
                .getOrDefault(context.packageName)
        }

    /** `sendCrashReports` in the data folder's settings.json (Turu's `AppSettings`). */
    private fun consented(context: Context): Boolean {
        val settings = File(context.getExternalFilesDir(null) ?: context.filesDir, "settings.json")
        return try {
            JSONObject(settings.readText()).optBoolean("sendCrashReports", false)
        } catch (_: Exception) {
            // No settings yet: not asked yet.
            false
        }
    }
}
