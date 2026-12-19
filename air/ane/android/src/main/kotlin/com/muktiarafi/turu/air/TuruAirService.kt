package com.muktiarafi.turu.air

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import com.muktiarafi.turu.shared.CrashApp
import com.muktiarafi.turu.shared.CrashReports
import com.muktiarafi.turu.shared.CrashUploads
import com.muktiarafi.turu.shared.Foreground

/** What Turu Mas's crash records and uploads say about it (the shared module's `CrashApp`). */
internal val CRASH_APP = CrashApp(
    name = "Turu Mas",
    sentryDsn = BuildConfig.SENTRY_DSN,
    release = "turu-mas",
    // Turu's Sentry project takes both apps' reports.
    client = "air",
    memoryHint = "One game client uses about 200 MB, more while a map loads. Closing other apps (or tabs) " +
        "while Turu Mas runs helps.",
)

/**
 * Keeps the AIR app's process running off screen: a foreground service, so Android neither
 * freezes the process nor cuts its network. As Turu's TuruService does for the Ruffle build, its
 * notification shows the loaded script's state (`notify.rs`, through [Bridge.status]) with Pause
 * and Stop while it runs and Start while it's loaded and stopped, and it holds a partial wake lock
 * while any tab has active background work or relogin (plus a low-latency Wi-Fi lock while on
 * screen).
 */
class TuruAirService : Service() {
    private lateinit var wakeLock: PowerManager.WakeLock
    private var wifiLock: WifiManager.WifiLock? = null
    private var stopScreenListen: (() -> Unit)? = null

    override fun onCreate() {
        super.onCreate()
        instance = this
        CrashUploads.start(applicationContext, CRASH_APP)
        CrashReports.collect(applicationContext, CRASH_APP)
        val power = getSystemService(POWER_SERVICE) as PowerManager
        wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Turu:air").apply {
            setReferenceCounted(false)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            wifiLock = runCatching {
                applicationContext.getSystemService(WifiManager::class.java)
                    ?.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "Turu:air")
                    ?.apply { setReferenceCounted(false) }
            }.getOrNull()
        }
        stopScreenListen = Foreground.listen { updateLocks() }
        if (Build.VERSION.SDK_INT >= 26) {
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, appName(), NotificationManager.IMPORTANCE_LOW),
            )
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START -> Bridge.nativeAction("start")
            ACTION_PAUSE -> Bridge.nativeAction("pause")
            ACTION_STOP -> Bridge.nativeAction("stop")
            else -> {
                intent?.getStringExtra(EXTRA_TEXT)?.let { if (shown.title == null) shown = shown.copy(text = it) }
                startForegroundWith(build())
            }
        }
        apply()
        return START_NOT_STICKY
    }

    private fun startForegroundWith(notification: Notification) {
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(ID, notification)
        }
    }

    /**
     * Holds [wakeLock] while [shown.awake] (active background work or relogin), and [wifiLock]
     * (`WIFI_MODE_FULL_LOW_LATENCY`) only while [shown.awake] and [Foreground.activity] is on
     * screen (Android 10+ ignores low-latency Wi-Fi locks off screen, and holding them in
     * background triggers OEM power killers). Main thread only.
     */
    private fun updateLocks() {
        if (instance !== this) return
        val awake = shown.awake
        if (awake && !wakeLock.isHeld) {
            wakeLock.acquire()
        } else if (!awake && wakeLock.isHeld) {
            wakeLock.release()
        }
        val wantWifi = awake && Foreground.activity != null
        wifiLock?.let { lock ->
            runCatching {
                if (wantWifi && !lock.isHeld) {
                    lock.acquire()
                } else if (!wantWifi && lock.isHeld) {
                    lock.release()
                }
            }
        }
    }

    /** Shows [shown], and updates the wake and Wi-Fi locks. */
    private fun apply() {
        updateLocks()
        getSystemService(NotificationManager::class.java).notify(ID, build())
    }

    private fun action(action: String, code: Int): PendingIntent {
        val intent = Intent(this, TuruAirService::class.java).setAction(action)
        return PendingIntent.getService(this, code, intent, PendingIntent.FLAG_IMMUTABLE)
    }

    private fun build(): Notification {
        // Android 8+ (app.xml's minimum): notifications go to a channel.
        val builder = Notification.Builder(this, CHANNEL)
        packageManager.getLaunchIntentForPackage(packageName)?.let { open ->
            builder.setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
        }
        builder
            .setSmallIcon(applicationInfo.icon)
            .setContentTitle(shown.title ?: appName())
            .setContentText(shown.text)
            // The expanded layout, as Turu's: with the plain one the shade cut the buttons off.
            .setStyle(Notification.BigTextStyle().bigText(shown.text))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
        if (shown.running) {
            builder.addAction(
                Notification.Action.Builder(null, if (shown.paused) "Resume" else "Pause", action(ACTION_PAUSE, 1)).build(),
            )
            builder.addAction(Notification.Action.Builder(null, "Stop", action(ACTION_STOP, 2)).build())
        } else if (shown.startable) {
            builder.addAction(Notification.Action.Builder(null, "Start", action(ACTION_START, 3)).build())
        }
        return builder.build()
    }

    /** The app's name, as the launcher shows it ("Turu Mas"). */
    private fun appName(): String = applicationInfo.loadLabel(packageManager).toString()

    override fun onDestroy() {
        stopScreenListen?.invoke()
        stopScreenListen = null
        if (instance === this) instance = null
        if (wakeLock.isHeld) {
            wakeLock.release()
        }
        wifiLock?.let { lock ->
            runCatching { if (lock.isHeld) lock.release() }
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    /** What the notification shows; `title` null until the engine has sent a state (the app's name). */
    private data class Shown(
        val title: String? = null,
        val text: String = "Running",
        val running: Boolean = false,
        val paused: Boolean = false,
        val startable: Boolean = false,
        /** Some tab has active background work or relogin: the wake lock is held (and Wi-Fi lock while on screen). */
        val awake: Boolean = false,
    )

    companion object {
        const val EXTRA_TEXT = "text"
        const val ACTION_START = "com.muktiarafi.turu.air.START"
        const val ACTION_PAUSE = "com.muktiarafi.turu.air.PAUSE"
        const val ACTION_STOP = "com.muktiarafi.turu.air.STOP"
        private const val CHANNEL = "turu_air"
        private const val ID = 1

        @Volatile
        private var instance: TuruAirService? = null

        /** The latest state, kept for a service that starts after it came. */
        @Volatile
        private var shown = Shown()
        private val main = Handler(Looper.getMainLooper())

        /** The engine's state (any thread): shown on the main thread. */
        fun status(title: String, text: String, running: Boolean, paused: Boolean, startable: Boolean, awake: Boolean) {
            shown = Shown(title, text, running, paused, startable, awake)
            main.post { instance?.apply() }
        }
    }
}
