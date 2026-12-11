package com.muktiarafi.turu

import android.app.ActivityManager
import android.app.usage.UsageStatsManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import com.muktiarafi.turu.models.DiagnosticReport
import com.muktiarafi.turu.shared.CrashReports
import com.muktiarafi.turu.shared.CrashUploads
import java.io.File
import kotlin.concurrent.thread

/**
 * Android-side diagnostic report assembly, file sharing, clipboard copy, and battery settings
 * launcher (Logs > Share report / Copy report, and the background-freeze notice).
 */
object Diagnostics {
    private const val TAG = "turu"
    private const val MAX_CACHED_FILES = 3
    private val main = Handler(Looper.getMainLooper())

    /** Prepends Android device & power-restriction state to the Rust-generated [report]. */
    fun assemble(context: Context, report: DiagnosticReport, slot: Int?): String {
        val header = buildString {
            appendLine("=== Android environment ===")
            val abi = Build.SUPPORTED_ABIS.firstOrNull() ?: "unknown"
            appendLine("Device: ${Build.MANUFACTURER} ${Build.MODEL} (Android ${Build.VERSION.RELEASE}, API ${Build.VERSION.SDK_INT}, $abi)")
            val power = context.getSystemService(PowerManager::class.java)
            val unrestricted = power?.isIgnoringBatteryOptimizations(context.packageName) == true
            appendLine("Battery optimization: ${if (unrestricted) "Unrestricted" else "Optimized (restricted in background)"}")
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                val am = context.getSystemService(ActivityManager::class.java)
                val bgRestricted = am?.isBackgroundRestricted == true
                appendLine("Background restricted: ${if (bgRestricted) "Yes" else "No"}")
                val usage = context.getSystemService(UsageStatsManager::class.java)
                val bucket = usage?.appStandbyBucket?.let(::standbyBucketName) ?: "unknown"
                appendLine("App standby bucket: $bucket")
            }
            val powerSaver = power?.isPowerSaveMode == true
            appendLine("Power saver: ${if (powerSaver) "On" else "Off"}")
            if (slot != null && slot > 0) {
                val lastExit = CrashReports.lastExit(context, "${context.packageName}:c$slot")
                if (lastExit != null) {
                    appendLine("Last slot :c$slot exit: reason=${lastExit.reason}, status=${lastExit.status}")
                }
            }
            appendLine()
        }
        return header + report.text
    }

    /**
     * Stages the assembled report on a background thread as a `.txt` attachment via [FileProvider]
     * (keeping the newest [MAX_CACHED_FILES] files so in-flight share targets stay valid), then
     * launches the Android share chooser on the main thread with [ClipData] and read-URI grants.
     */
    fun share(context: Context, report: DiagnosticReport, slot: Int?, onDone: (String?) -> Unit = {}) {
        val appContext = context.applicationContext
        thread(name = "Turu Diagnostics") {
            val fullText = assemble(appContext, report, slot)
            val fileUri = runCatching {
                val dir = File(appContext.cacheDir, "diagnostics").apply { mkdirs() }
                val safeName = sanitizeFileName(report.fileName)
                val file = File(dir, safeName)
                file.writeText(fullText)
                pruneCache(dir, keep = file)
                FileProvider.getUriForFile(appContext, "${appContext.packageName}.fileprovider", file)
            }.onFailure { e ->
                Log.w(TAG, "Couldn't stage diagnostic report file; sharing as plain text: $e")
            }.getOrNull()

            main.post {
                val send = Intent(Intent.ACTION_SEND)
                    .setType("text/plain")
                    .putExtra(Intent.EXTRA_SUBJECT, report.subject)
                if (fileUri != null) {
                    send.putExtra(Intent.EXTRA_STREAM, fileUri)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    send.clipData = ClipData.newUri(context.contentResolver, report.subject, fileUri)
                } else {
                    send.putExtra(Intent.EXTRA_TEXT, fullText)
                }
                val chooser = Intent.createChooser(send, null)
                if (fileUri != null) {
                    chooser.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                try {
                    context.startActivity(chooser)
                    onDone(null)
                } catch (e: ActivityNotFoundException) {
                    Log.w(TAG, "Nothing shares diagnostic reports: $e")
                    onDone("No app available to share diagnostic reports")
                }
            }
        }
    }

    /** Assembles the report off the UI thread and copies it to the system clipboard. */
    fun copy(context: Context, report: DiagnosticReport, slot: Int?, onDone: (String?) -> Unit = {}) {
        val appContext = context.applicationContext
        thread(name = "Turu Diagnostics") {
            val fullText = assemble(appContext, report, slot)
            main.post {
                val error = runCatching {
                    val clipboard = context.getSystemService(ClipboardManager::class.java)
                        ?: error("Clipboard unavailable")
                    clipboard.setPrimaryClip(ClipData.newPlainText(report.subject, fullText))
                }.exceptionOrNull()?.let { e ->
                    Log.w(TAG, "Couldn't copy diagnostic report: $e")
                    "Couldn't copy report (use Share instead)"
                }
                onDone(error)
            }
        }
    }

    /**
     * Assembles the redacted diagnostic report and uploads it directly to Sentry off the UI thread.
     * Calls [onDone] on the main thread with the short reference ID or an error message.
     */
    fun send(
        context: Context,
        report: DiagnosticReport,
        slot: Int?,
        note: String,
        tabMode: String?,
        onDone: (Result<String>) -> Unit,
    ) {
        val appContext = context.applicationContext
        thread(name = "Turu Diagnostics") {
            val result = runCatching {
                val fullText = assemble(appContext, report, slot)
                val safeName = sanitizeFileName(report.fileName)
                CrashUploads.sendDiagnosticReport(
                    note = note,
                    fileName = safeName,
                    reportBytes = fullText.toByteArray(Charsets.UTF_8),
                    tabMode = tabMode,
                )
            }.fold(
                onSuccess = { it },
                onFailure = { e ->
                    Log.w(TAG, "Couldn't prepare diagnostic report: $e")
                    Result.failure(e)
                },
            )
            main.post { onDone(result) }
        }
    }

    /** Copies a short report reference ID to the system clipboard. */
    fun copyReferenceId(context: Context, id: String) {
        runCatching {
            context.getSystemService(ClipboardManager::class.java)
                ?.setPrimaryClip(ClipData.newPlainText("Turu report ID", id))
        }
    }

    /**
     * Opens the battery optimization exemption dialog if Turu isn't Unrestricted yet, or the app's
     * system settings page otherwise (for OEM-specific background/autostart controls).
     */
    fun openBatterySettings(context: Context) {
        val power = context.getSystemService(PowerManager::class.java)
        val unrestricted = power?.isIgnoringBatteryOptimizations(context.packageName) == true
        val packageUri = "package:${context.packageName}".toUri()
        if (!unrestricted) {
            try {
                context.startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, packageUri))
                return
            } catch (e: ActivityNotFoundException) {
                Log.w(TAG, "No battery optimization prompt on this device: $e")
            } catch (e: SecurityException) {
                Log.w(TAG, "Battery optimization prompt refused on this device: $e")
            }
        }
        try {
            context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, packageUri))
        } catch (e: ActivityNotFoundException) {
            Log.w(TAG, "No app details settings on this device: $e")
        }
    }

    /** Formats a freeze duration in seconds concisely for the background-freeze notice. */
    fun formatFreezeDuration(secs: Long): String {
        if (secs < 60) return "$secs s"
        val minutes = secs / 60
        val rem = secs % 60
        return if (rem == 0L || minutes >= 10) "$minutes min" else "${minutes}m ${rem}s"
    }

    private fun sanitizeFileName(raw: String): String {
        val base = raw.substringAfterLast('/').substringAfterLast('\\').trim()
        return if (base.isEmpty() || base == "." || base == "..") "turu-diagnostics.txt" else base
    }

    private fun pruneCache(dir: File, keep: File) {
        val files = dir.listFiles()?.filter { it.isFile && it != keep } ?: return
        files.sortedByDescending { it.lastModified() }
            .drop((MAX_CACHED_FILES - 1).coerceAtLeast(0))
            .forEach { it.delete() }
    }

    private fun standbyBucketName(bucket: Int): String = when {
        bucket <= 5 -> "EXEMPTED ($bucket)"
        bucket <= UsageStatsManager.STANDBY_BUCKET_ACTIVE -> "ACTIVE ($bucket)"
        bucket <= UsageStatsManager.STANDBY_BUCKET_WORKING_SET -> "WORKING_SET ($bucket)"
        bucket <= UsageStatsManager.STANDBY_BUCKET_FREQUENT -> "FREQUENT ($bucket)"
        bucket <= UsageStatsManager.STANDBY_BUCKET_RARE -> "RARE ($bucket)"
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && bucket == UsageStatsManager.STANDBY_BUCKET_RESTRICTED ->
            "RESTRICTED ($bucket)"
        bucket >= 50 -> "NEVER ($bucket)"
        else -> "BUCKET_$bucket"
    }
}
