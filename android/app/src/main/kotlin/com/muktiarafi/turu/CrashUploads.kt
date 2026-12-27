package com.muktiarafi.turu

import android.app.ActivityManager
import android.app.Application
import android.app.ApplicationExitInfo
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.annotation.DoNotInline
import androidx.annotation.RequiresApi
import androidx.core.content.pm.PackageInfoCompat
import io.sentry.Attachment
import io.sentry.Breadcrumb
import io.sentry.Hint
import io.sentry.Sentry
import io.sentry.SentryEvent
import io.sentry.SentryLevel
import io.sentry.android.core.SentryAndroid
import io.sentry.hints.AbnormalExit
import io.sentry.hints.NativeCrashExit
import io.sentry.protocol.Message
import io.sentry.protocol.SentryId
import io.sentry.util.HintUtils
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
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
 * Sentry catches Java and native crashes as they happen (its NDK part, so a phone that keeps
 * tombstones to itself still reports), reads tombstones and ANRs from Android's exit records, and
 * sends them at the next start. A Rust panic's message goes with the native crash its abort makes
 * ([panicked]); exits Sentry doesn't catch (low memory, a battery saver's kill) go as
 * [CrashReports]' reports ([exit]).
 *
 * Only builds made with a DSN (`BuildConfig.SENTRY_DSN`) have it: without one, [available] is
 * false, nothing starts and the question isn't asked. Sentry sends no personal data
 * (`sendDefaultPii` off: no IP address, no account), no screenshots and no logs.
 */
object CrashUploads {
    private const val TAG = "turu"
    private const val RELEASE_PREFIX = "turu-android"
    private const val SYNC_TIMEOUT_MS = 5_000L
    private val main by lazy { Handler(Looper.getMainLooper()) }
    private val exitsLock = Any()

    @Volatile
    private var context: Context? = null

    @Volatile
    private var started = false

    /** Whether this build can send crash reports. */
    fun available(): Boolean = BuildConfig.SENTRY_DSN.isNotEmpty()

    /** Starts Sentry if the user said yes. Once per process, before the engine starts. */
    @Synchronized
    fun start(appContext: Context) {
        if (context != null) {
            return
        }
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
        Sentry.captureEvent(
            buildMessageEvent(
                message = "The GPU stopped working: $why",
                level = SentryLevel.WARNING,
                fingerprint = listOf("gpu-lost"),
                tags = mapOf("gpu" to "lost"),
            ),
        )
    }

    /**
     * The phone reached Android's `SEVERE` thermal status (docs/THERMAL_PROPOSAL.md, M0): how often
     * phones get hot, beside the exits. A warning of its own, grouped as one issue.
     */
    fun phoneHot(summary: String) {
        if (!started) {
            return
        }
        Sentry.captureEvent(
            buildMessageEvent(
                message = "The phone got hot: $summary",
                level = SentryLevel.WARNING,
                fingerprint = listOf("phone-hot"),
                tags = mapOf("thermal" to "severe"),
            ),
        )
    }

    /**
     * An exit Sentry doesn't catch itself (low memory, a kill), with the app's report attached.
     * `tabs`: the tabs open at the end and the most this run, when the tabs log had them;
     * `process`: the process that ended (Turu's process tabs: `com.muktiarafi.turu:c1` for slot 1);
     * `kind`: whether something ran in it ([CrashReports.ExitKind]); `tabProcesses`: for the
     * window's process, the tabs' processes running as the exit was read, by count ("2 before");
     * `tabLogs`: for the window's process, how many tabs' logs (`memory`/`tabs`) ran on past its exit;
     * `signal`: for `REASON_SIGNALED`, the POSIX signal number (native crash signals get their own
     * fingerprint and error level instead of merging into OS-kill issues).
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
        signal: Int? = null,
    ) {
        if (!started) {
            return
        }
        val event = buildExitEvent(
            reason = reason,
            summary = summary,
            tabs = tabs,
            process = process,
            kind = kind,
            tabProcesses = tabProcesses,
            tabLogs = tabLogs,
            signal = signal,
        )
        val hint = Hint.withAttachment(Attachment(report.absolutePath, report.name, "text/plain"))
        Sentry.captureEvent(event, hint)
    }

    /**
     * Builds a message [SentryEvent] with per-event tags, extras, and fingerprint attached directly
     * to the event instead of a `ScopeCallback`. In Sentry Android 8.x, mutating a cloned `Scope`
     * still notifies `PersistingScopeObserver`, which would persist per-event tags and fingerprints
     * onto disk and poison subsequent tombstone/ANR events (e.g. a fatal `:c1` SIGSEGV tombstone
     * inheriting `main`'s `window_alone` fingerprint and landing in TURU-ANDROID-15).
     */
    internal fun buildMessageEvent(
        message: String,
        level: SentryLevel,
        fingerprint: List<String>,
        tags: Map<String, String> = emptyMap(),
        extras: Map<String, Any> = emptyMap(),
    ): SentryEvent = SentryEvent().apply {
        this.message = Message().apply { formatted = message }
        this.level = level
        this.fingerprints = fingerprint
        for ((k, v) in tags) {
            setTag(k, v)
        }
        for ((k, v) in extras) {
            setExtra(k, v)
        }
    }

    internal fun exitLevel(
        kind: CrashReports.ExitKind,
        reason: String,
        nativeCrash: Boolean = false,
    ): SentryLevel = if (nativeCrash) {
        SentryLevel.ERROR
    } else {
        when (kind) {
            // Nothing ran in an idle process, or Android reclaimed the cached window while tabs kept
            // running (non-CPU evictions like `[TOO MANY EMPTY PROCS]` / `SwipeUpClean`): record as
            // info, keeping CPU kills (`EXCESSIVE_RESOURCE_USAGE`) and running-tab kills as warnings.
            CrashReports.ExitKind.IDLE -> SentryLevel.INFO
            CrashReports.ExitKind.WINDOW_ALONE ->
                if (reason == "EXCESSIVE_RESOURCE_USAGE") SentryLevel.WARNING else SentryLevel.INFO
            CrashReports.ExitKind.RUNNING -> SentryLevel.WARNING
        }
    }

    internal fun buildExitEvent(
        reason: String,
        summary: String,
        tabs: Pair<Int, Int>? = null,
        process: String? = null,
        kind: CrashReports.ExitKind = CrashReports.ExitKind.RUNNING,
        tabProcesses: String? = null,
        tabLogs: Int? = null,
        signal: Int? = null,
    ): SentryEvent {
        val tags = linkedMapOf("exit_reason" to reason)
        // The process that ended, not the one sending this (options' own "process" tag).
        process?.let { tags["process"] = processTag(it) }
        tabs?.let { (open, most) ->
            tags["tabs"] = open.toString()
            tags["tabs_most"] = most.toString()
        }
        tabProcesses?.let { tags["tab_processes"] = it }
        tabLogs?.let { tags["tab_logs"] = it.toString() }
        signal?.let { tags["signal"] = it.toString() }
        val nativeCrash = reason == "SIGNALED" && signal != null && CrashReports.isNativeCrashSignal(signal)
        // One issue per exit reason: Sentry otherwise groups every exit by this call's stack,
        // and a ColorOS CPU kill, low-memory kills and a start timeout became one issue. The
        // window's process ending alone has its own (the tabs played on); so has a process with
        // nothing running, cleared from the background ("empty #9", low memory). Native crash
        // signals reported via REASON_SIGNALED (e.g. SIGABRT) get their own per-signal crash
        // issue instead of merging into OS kills.
        val fingerprint = when {
            nativeCrash -> {
                tags["native_crash"] = "yes"
                listOf("android-exit", reason, "native-crash", "signal-$signal")
            }
            kind == CrashReports.ExitKind.WINDOW_ALONE -> {
                tags["window_alone"] = "yes"
                listOf("android-exit", reason, "window-alone")
            }
            kind == CrashReports.ExitKind.IDLE -> {
                tags["idle"] = "yes"
                listOf("android-exit", reason, "idle")
            }
            else -> listOf("android-exit", reason)
        }
        return buildMessageEvent(
            message = summary,
            level = exitLevel(kind, reason, nativeCrash),
            fingerprint = fingerprint,
            tags = tags,
        )
    }

    internal fun buildDiagnosticEvent(
        title: String,
        cleanNote: String,
        tabMode: String?,
    ): SentryEvent {
        val tags = linkedMapOf("user_report" to "yes")
        tabMode?.let { tags["tab_mode"] = it }
        val extras = if (cleanNote.isNotEmpty()) mapOf<String, Any>("note" to cleanNote.take(500)) else emptyMap()
        return buildMessageEvent(
            message = title,
            level = SentryLevel.INFO,
            fingerprint = listOf("user-report"),
            tags = tags,
            extras = extras,
        )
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
            val event = buildDiagnosticEvent(title, cleanNote, tabMode)
            val hint = Hint.withAttachment(Attachment(reportBytes, fileName, "text/plain"))
            val id = Sentry.captureEvent(event, hint)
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
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        val code = PackageInfoCompat.getLongVersionCode(info)
        val debug = context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        val procTag = processTag(processName(context))
        val exitsFile = File(context.filesDir, "sentry-exits.txt")
        val packageName = context.packageName
        val lookupExitProcess: (String, Long) -> String? = { kind, at ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Api30.exitProcessTag(context, kind, at)
            } else {
                null
            }
        }
        SentryAndroid.init(context) { options ->
            options.dsn = BuildConfig.SENTRY_DSN
            // As the engine's version (`turu::VERSION`) and the release workflow's symbols.
            options.release = RELEASE_PREFIX + "@" + info.versionName
            options.dist = code.toString()
            options.environment = if (debug) "debug" else "release"
            // Isolate Sentry's disk cache (persisted scope, NDK outbox, envelope cache) per process
            // so `main` and `:c1`..`:c20` never clobber each other's scope or double-send envelopes.
            options.cacheDirPath = cacheDir(context.cacheDir, procTag).absolutePath
            // Set process-global tags in options before async integrations (Tombstone/ANR) run, so
            // they are never raced by post-init `Sentry.setTag(...)` calls.
            options.setTag("process", procTag)
            // No IP address and no user data: Sentry's `sendDefaultPii`, off by default, left so.
            options.isAttachScreenshot = false
            options.isAttachViewHierarchy = false
            // Native crashes: the NDK handler as they happen, merged with the tombstone where
            // Android hands it over (Android 12+), the raw tombstone attached.
            options.isEnableNdk = true
            options.isTombstoneEnabled = true
            options.isAttachRawTombstone = true
            // Each of the app's processes reads Android's exit record as it starts: one report per exit.
            options.setBeforeSend { event, hint ->
                prepareBeforeSend(
                    exitsFile = exitsFile,
                    event = event,
                    hint = hint,
                    currentProcTag = procTag,
                    packageName = packageName,
                    lookupExitProcess = lookupExitProcess,
                )
            }
        }
        // Clear any stale `panic` tag/extra persisted by a previous crashed session on disk;
        // queued on Sentry's single-threaded executor after Tombstone/ANR startup integrations.
        Sentry.removeTag("panic")
        Sentry.removeExtra("panic")
        started = true
        Log.i(TAG, "Crash reports: on")
    }

    internal fun prepareBeforeSend(
        exitsFile: File,
        event: SentryEvent,
        hint: Hint,
        currentProcTag: String,
        packageName: String,
        lookupExitProcess: (kind: String, at: Long) -> String? = { _, _ -> null },
        nowMs: Long = System.currentTimeMillis(),
    ): SentryEvent? {
        val kind = event.exceptions?.firstNotNullOfOrNull { it.mechanism?.type?.let(EXIT_MECHANISMS::get) }
        if (kind != null) {
            val at = exitTimestamp(event, hint)
            val crashedProc = (if (kind == "tombstone") tombstoneProcessTag(event, packageName) else null)
                ?: at?.let { lookupExitProcess(kind, it) }
            // Give the crashed process itself a grace window to restart and upload its own
            // tombstone/ANR merged with its per-process NDK outbox and persisted scope
            // (`panicked()` + GPU breadcrumbs). Marking capture failed leaves the exit unmarked
            // in this process's cache so it can still upload as a fallback if the crashed slot
            // never restarts.
            if (crashedProc != null && crashedProc != currentProcTag && at != null) {
                val ageMs = nowMs - at
                if (ageMs in 0 until OTHER_PROCESS_GRACE_MS) {
                    HintUtils.setCaptureFailed(hint)
                    return null
                }
            }
            if (!firstToSend(exitsFile, kind, at)) {
                return null
            }
            if (crashedProc != null) {
                event.setTag("process", crashedProc)
            } else if (event.getTag("process") == null) {
                event.setTag("process", currentProcTag)
            }
        } else if (event.getTag("process") == null) {
            event.setTag("process", currentProcTag)
        }
        return event
    }

    private fun exitTimestamp(event: SentryEvent, hint: Hint): Long? {
        val sdkHint = HintUtils.getSentrySdkHint(hint)
        val hintTs = when (sdkHint) {
            is NativeCrashExit -> sdkHint.timestamp()
            is AbnormalExit -> sdkHint.timestamp()
            else -> null
        }
        return hintTs ?: event.timestamp?.time
    }

    /**
     * Whether this process is the first to send an exit-record report (`tombstone` or `anr`) at
     * timestamp `at`. Sentry reads Android's exit record in every process as it starts, and each
     * process has its own isolated Sentry cache directory, so processes starting together would
     * each send the same tombstone: here the exit's time is claimed in the shared
     * `files/sentry-exits.txt` under a dedicated lock file every process takes, written atomically
     * via temp-file rename so a crash mid-write cannot wipe the dedup list.
     */
    internal fun firstToSend(exitsFile: File, kind: String, at: Long?): Boolean = synchronized(exitsLock) {
        if (at == null) return@synchronized true
        val key = "$kind $at"
        try {
            val dir = exitsFile.parentFile
            if (dir != null && !dir.exists()) dir.mkdirs()
            val lockFile = File(dir, "${exitsFile.name}.lock")
            RandomAccessFile(lockFile, "rw").use { lock ->
                lock.channel.lock().use {
                    val sent = if (exitsFile.isFile) {
                        exitsFile.readLines(Charsets.UTF_8)
                            // Strip ASCII control chars including any leading `\u0000` left by older builds.
                            .map { it.trim { ch -> ch <= ' ' } }
                            .filter { it.isNotEmpty() }
                            .toMutableList()
                    } else {
                        mutableListOf()
                    }
                    if (key in sent) {
                        logInfo("Crash reports: $kind of ${Date(at)} sent by another process already")
                        return@synchronized false
                    }
                    sent.add(key)
                    val content = sent.takeLast(KEEP_EXITS).joinToString("\n", postfix = "\n")
                    val tmp = File(dir, ".tmp-${exitsFile.name}")
                    tmp.writeText(content, Charsets.UTF_8)
                    if (!tmp.renameTo(exitsFile)) {
                        exitsFile.writeText(content, Charsets.UTF_8)
                        tmp.delete()
                    }
                    true
                }
            }
        } catch (e: IOException) {
            logWarn("Couldn't check whether another process sent a report", e)
            true
        }
    }

    /** Per-process Sentry cache directory under `<baseCacheDir>/sentry/<safeProcessTag>`. */
    internal fun cacheDir(baseCacheDir: File, processTag: String): File =
        File(File(baseCacheDir, "sentry"), cacheDirName(processTag))

    internal fun cacheDirName(processTag: String): String {
        val clean = processTag.replace(UNSAFE_CACHE_CHARS, "_").trim('.')
        return if (clean.isEmpty()) "main" else clean
    }

    /**
     * Extracts the crashed process tag (`"main"`, `"c1"`, ...) from a Sentry tombstone event,
     * checking `event.message` as well as `event.exceptions[].value`.
     */
    internal fun tombstoneProcessTag(event: SentryEvent, packageName: String): String? {
        tombstoneProcessTag(event.message?.formatted, packageName)?.let { return it }
        tombstoneProcessTag(event.message?.message, packageName)?.let { return it }
        event.exceptions?.forEach { ex ->
            tombstoneProcessTag(ex.value, packageName)?.let { return it }
        }
        return null
    }

    /**
     * Extracts the crashed process tag (`"main"`, `"c1"`, ...) from a Sentry tombstone message such
     * as `"Fatal signal SIGSEGV (11), SEGV_MAPERR (1), pid = 22194 (com.muktiarafi.turu:c1)"`.
     * Returns null when the message does not name a process belonging to `packageName`.
     */
    internal fun tombstoneProcessTag(message: String?, packageName: String): String? {
        if (message.isNullOrEmpty() || packageName.isEmpty()) return null
        val prefix = "($packageName"
        val start = message.indexOf(prefix)
        if (start < 0) return null
        val end = message.indexOf(')', start + prefix.length)
        if (end < 0) return null
        val name = message.substring(start + 1, end)
        if (name != packageName && !name.startsWith("$packageName:")) return null
        return processTag(name)
    }

    /** Sentry's mechanisms for the reports it reads from Android's exit record, by kind. */
    private val EXIT_MECHANISMS = mapOf(
        "Tombstone" to "tombstone",
        "TombstoneMerged" to "tombstone",
        "AppExitInfo" to "anr",
    )

    private val UNSAFE_CACHE_CHARS = Regex("[^A-Za-z0-9._-]")

    /** How long another process defers uploading a different process's tombstone/ANR so the crashed process can merge & enrich it first. */
    internal const val OTHER_PROCESS_GRACE_MS = 120_000L

    /** The most recent Android exit records inspected when looking up an exit's process name. */
    private const val MAX_EXIT_LOOKUP = 32

    /** The exits remembered as sent (Android keeps a few per app). */
    private const val KEEP_EXITS = 64

    @RequiresApi(Build.VERSION_CODES.R)
    private object Api30 {
        @DoNotInline
        fun exitProcessTag(context: Context, kind: String, at: Long): String? = try {
            val expectedReason = when (kind) {
                "tombstone" -> ApplicationExitInfo.REASON_CRASH_NATIVE
                "anr" -> ApplicationExitInfo.REASON_ANR
                else -> return null
            }
            val activities = context.getSystemService(ActivityManager::class.java) ?: return null
            activities.getHistoricalProcessExitReasons(context.packageName, 0, MAX_EXIT_LOOKUP)
                .firstOrNull { it.reason == expectedReason && it.timestamp == at }
                ?.processName
                ?.let(::processTag)
        } catch (_: Throwable) {
            null
        }
    }

    /** "main" for the app's own process, else the part after its ':' ("c1" for `…turu:c1`). */
    internal fun processTag(name: String): String = name.substringAfter(':', "").ifEmpty { "main" }

    private fun logInfo(message: String) {
        try {
            Log.i(TAG, message)
        } catch (_: RuntimeException) {
            // Unmocked android.util.Log in JVM unit tests.
        }
    }

    private fun logWarn(message: String, cause: Throwable) {
        try {
            Log.w(TAG, message, cause)
        } catch (_: RuntimeException) {
            // Unmocked android.util.Log in JVM unit tests.
        }
    }

    /** This process's name (`com.muktiarafi.turu`, `com.muktiarafi.turu:c1`). */
    private fun processName(context: Context): String =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            Application.getProcessName()
        } else {
            runCatching { File("/proc/self/cmdline").readText().trimEnd('\u0000') }
                .getOrDefault(context.packageName)
        }

    @Serializable
    private data class CrashConsent(val sendCrashReports: Boolean? = null)

    private val settingsJson = Json { ignoreUnknownKeys = true }

    internal fun parseConsent(json: String): Boolean = try {
        settingsJson.decodeFromString<CrashConsent>(json).sendCrashReports == true
    } catch (_: Exception) {
        false
    }

    /** `sendCrashReports` in the data folder's settings.json (Turu's `AppSettings`). */
    private fun consented(context: Context): Boolean {
        val settings = File(context.getExternalFilesDir(null) ?: context.filesDir, "settings.json")
        return try {
            parseConsent(settings.readText())
        } catch (_: Exception) {
            // No settings yet: not asked yet.
            false
        }
    }
}
