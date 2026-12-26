package com.muktiarafi.turu.shared

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.os.Build
import android.util.Log
import androidx.core.content.IntentCompat
import java.io.File

/**
 * Installs a downloaded update's APK over the running app with Android's [PackageInstaller]
 * (both apps' update windows: `turu_frontend`'s `client_update.rs`). The engine downloads the APK
 * and checks it against the release's `SHA256SUMS.txt` first; this writes it into an install
 * session and commits it. Android then (the first time) asks to allow installs from this app,
 * installs, and stops the app; the user opens the new version. Android 12+ installs an app's own
 * update without a confirmation (`setRequireUserAction` below, with
 * `UPDATE_PACKAGES_WITHOUT_USER_ACTION` in both manifests); before 12, or when Android still wants
 * one, it asks the user to confirm.
 *
 * Android's confirmation is an activity, which an app can start only while it's on screen: when
 * the download ends with the app in the background, it is shown when one of the app's
 * activities comes back.
 */
object PackageUpdate {
    /** [done]'s statuses: installed (the process is usually stopped first), cancelled, failed. */
    const val INSTALLED = 0
    const val CANCELLED = 1
    const val FAILED = 2

    private const val ACTION = "com.muktiarafi.turu.shared.PACKAGE_INSTALL"

    /** What gets the outcome of the install in progress. */
    @Volatile
    private var done: ((Int, String?) -> Unit)? = null

    /** Android's confirmation, while it waits for an activity of the app to be on screen. */
    @Volatile
    private var confirm: Intent? = null

    private var watching = false

    /**
     * Installs the APK at `path`, deleting it once it's in the session. `done` gets [INSTALLED],
     * [CANCELLED] or [FAILED] with Android's message, on the main thread. Null when the session
     * was committed, else why not. From any thread but the main one (it copies the file).
     * `context` is the activity on screen, which shows Android's confirmation.
     *
     * `targetPackage` defaults to this app (self-update). Pass another package name (e.g., Turu
     * Mas installing the main Turu app) to install a sibling package instead; Android always asks
     * for confirmation in that case.
     */
    fun install(
        context: Context,
        path: String,
        targetPackage: String? = null,
        done: (Int, String?) -> Unit,
    ): String? = try {
        val app = context.applicationContext
        val selfUpdate = targetPackage == null || targetPackage == app.packageName
        Foreground.watch(app, context as? Activity)
        watch(app)
        val file = File(path)
        val installer = app.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setAppPackageName(targetPackage ?: app.packageName)
        params.setSize(file.length())
        // Android 12+: an app updating itself, with REQUEST_INSTALL_PACKAGES and a recent target
        // SDK, may install without Android's confirmation. Android decides; when it still wants
        // one, the session reports STATUS_PENDING_USER_ACTION as before and [receiver] shows it.
        // Installing a separate package always asks the user.
        if (selfUpdate && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        }
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { session ->
                session.openWrite("update.apk", 0, file.length()).use { output ->
                    file.inputStream().use { it.copyTo(output) }
                    session.fsync(output)
                }
                file.delete()
                this.done = done
                val intent = Intent(ACTION).setPackage(app.packageName)
                // Mutable: the installer adds the status to it.
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
                session.commit(PendingIntent.getBroadcast(app, id, intent, flags).intentSender)
            }
        } catch (e: Exception) {
            installer.abandonSession(id)
            throw e
        }
        null
    } catch (e: Exception) {
        Log.w("turu", "Couldn't start installing the update: $e")
        e.toString()
    }

    /** Registers the install's receiver and shows a held confirmation on the next activity, once. */
    @Synchronized
    private fun watch(app: Context) {
        if (watching) return
        watching = true
        val filter = IntentFilter(ACTION)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            app.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            app.registerReceiver(receiver, filter)
        }
        Foreground.onResumed { a -> confirm?.let { show(a, it) } }
    }

    /** Shows Android's confirmation on `activity`; kept for the next activity if it can't. */
    private fun show(activity: Activity, intent: Intent) {
        confirm = try {
            activity.startActivity(intent)
            null
        } catch (e: Exception) {
            Log.w("turu", "Couldn't show the install confirmation: $e")
            intent
        }
    }

    /** The session's status, on the main thread. */
    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
            if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                val ask = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java) ?: return
                val activity = Foreground.activity
                if (activity != null) show(activity, ask) else confirm = ask
                return
            }
            confirm = null
            val outcome = when (status) {
                PackageInstaller.STATUS_SUCCESS -> INSTALLED
                PackageInstaller.STATUS_FAILURE_ABORTED -> CANCELLED
                else -> FAILED
            }
            val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
            Log.i("turu", "Update install: status $status ($message)")
            done?.invoke(outcome, message)
            done = null
        }
    }
}
