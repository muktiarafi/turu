package com.muktiarafi.turu

import android.app.ApplicationExitInfo
import android.app.ForegroundServiceStartNotAllowedException
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.PowerManager
import android.util.Log
import android.view.Surface
import androidx.annotation.DoNotInline
import androidx.annotation.RequiresApi
import androidx.core.os.BundleCompat
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Process tabs (docs/TAB_PROCESSES_PROPOSAL.md, M3): one tab's engine in a process of its own
 * (`android:process=":c1"` ... `":c20"`). A
 * foreground service with a notification of its own, started and bound by the activity (the shell,
 * [SlotShell]), which sends it its surface, touches and messages through a [Messenger]. The engine
 * is the Rust side's (`slots.rs`), set up from the slot's record (`slots/c<N>.json`). Android starts
 * a killed slot again by itself (`START_STICKY`), with or without the shell.
 */
abstract class SlotService(private val slot: Int) : Service() {
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    /**
     * Whether [completeStartup] ran. An instance waits without an engine when Android refused
     * `startForeground` (a restart in the background), or when Android's own restart isn't to try
     * again: the engine failed to start too often (`turu_frontend::init_failures`), or the phone
     * keeps killing it at the login screen (`idle_kills`). A start someone asks for completes it,
     * any other stops it.
     */
    @Volatile
    private var startedEngine = false
    private var title = "Turu"
    private var text = "Starting"
    private var running = false
    private var paused = false
    private var startable = false
    private var awake = false
    private var held = false

    /** Quit Turu was tapped while scripts run: the notification asks first ([ACTION_QUIT]). */
    private var confirming = false
    private val handler = Handler(Looper.getMainLooper())
    private val stopConfirming = Runnable { setConfirming(false) }

    override fun onCreate() {
        super.onCreate()
        // Each process has its own crash reports: this slot's crashes, and how the app's
        // processes ended since (collected once across processes), as the app's service does.
        CrashUploads.start(applicationContext)
        CrashReports.collect(applicationContext, recordSlotStart = true)
        Thermal.start(applicationContext)
        // Alerts (Notify Drop, a script stopped) from this slot: numbered apart from the other
        // slots', and posted while the shell says the app isn't on screen (no shell: it isn't).
        Alerts.init(applicationContext, R.drawable.ic_notification, ALERT_IDS * slot)
        Alerts.onScreen = { appOnScreen }
        Log.i(TAG, "Slot $slot: service created in process ${android.os.Process.myPid()}")
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Turu tabs", NotificationManager.IMPORTANCE_LOW),
        )
        // Quit Turu needs it too, in a slot without an engine: it forgets the restarts' passwords.
        Storage.init(applicationContext)
        val lastExit = CrashReports.lastExit(applicationContext, "$packageName:c$slot")
        val mayStart = nativeMayStart(
            dataFolder().absolutePath,
            slot,
            lastExit?.timestamp ?: 0L,
            lastExit?.reason ?: 0,
            lastExit?.status ?: 0,
        )
        if (!restartMayStartEngine(mayStart, lastExit)) {
            // Who asked isn't known here: [onStartCommand] says.
            Log.w(TAG, "Slot $slot: failed to start, or was killed while idle, too often; not started again by itself")
            CrashReports.noteEngine(applicationContext, slot, started = false)
            return
        }
        if (!startForegroundSafe(NOTIFICATION + slot, build())) {
            CrashReports.noteEngine(applicationContext, slot, started = false)
            stopSelf()
            return
        }
        completeStartup()
    }

    /** Completes slot initialization once `startForeground` has succeeded. */
    private fun completeStartup() {
        if (startedEngine) return
        startedEngine = true
        CrashReports.noteEngine(applicationContext, slot, started = true)
        // A slot starting is Turu opened again after a Quit Turu.
        quitting().delete()
        instance = this
        postSummary()
        // Wake lock stays held while the tab has active background work or relogin (`status`:
        // script, Auto, snippet, Scheduler, Butler follow, or relogin). On Android 10+,
        // `WifiLockManager` ignores `WIFI_MODE_FULL_LOW_LATENCY` while off screen, so `wifiLock`
        // is only held while both `awake` and `appOnScreen` are true ([updateLocks]).
        wakeLock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "turu:slot$slot")
            .apply { setReferenceCounted(false) }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            wifiLock = runCatching {
                applicationContext.getSystemService(WifiManager::class.java)
                    ?.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "turu:slot$slot")
                    ?.apply { setReferenceCounted(false) }
            }.getOrNull()
        }
        // How this slot's process last ended: after kills for memory, it may come back held
        // (`memory_kills.rs`). `gl_guard.rs` reads it too when its fallback to Vulkan after
        // crashes is on (`VULKAN_AFTER_CRASHES`, off now), and has to know where Android keeps no
        // records (-1).
        val exit = CrashReports.lastExit(applicationContext, "$packageName:c$slot")
        val exitTime = exit?.timestamp ?: if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) 0L else -1L
        nativeStartSlot(applicationContext, dataFolder().absolutePath, slot, exitTime, exit?.reason ?: 0, exit?.status ?: 0)
        nativeOnScreen(appOnScreen)
        nativeWakeLock(false)
    }

    /** The data folder, as `turu_bot::paths` has it. */
    private fun dataFolder() = getExternalFilesDir(null) ?: filesDir

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!startedEngine) {
            // An explicit foreground start arrived (the shell's, or Turu came back to the foreground
            // before an instance Android denied was destroyed): promote to foreground now so we honor the
            // startForegroundService contract instead of triggering ForegroundServiceDidNotStartInTimeException.
            val command = preStartCommand(intent != null, intent?.action)
            if (command == PreStartCommand.START && startForegroundSafe(NOTIFICATION + slot, build())) {
                completeStartup()
            } else {
                if (command == PreStartCommand.QUIT && (intent?.action == ACTION_QUIT_NOW || scriptsRunning() == 0)) quit()
                stopSelf(startId)
                return START_NOT_STICKY
            }
        }
        // Android refused the service before: started now, it has to be one.
        if (intent != null && lostForeground) startRegaining()
        // The notification's buttons, for this slot's tab.
        when (intent?.action) {
            ACTION_START -> nativeAction("start")
            ACTION_STOP -> nativeAction("stop")
            ACTION_PAUSE -> nativeAction("pause")
            ACTION_START_AGAIN -> nativeAction("start_again")
            ACTION_QUIT -> if (scriptsRunning() == 0) quit() else setConfirming(true)
            ACTION_QUIT_NOW -> quit()
            ACTION_QUIT_CANCEL -> setConfirming(false)
        }
        // Also after a failed start: this one may work, and Android must then bring the tab back
        // after a kill. What it returns can't be changed later, so [nativeMayStart] has the limit.
        return START_STICKY
    }

    /**
     * Quit Turu asks in the notification itself while scripts run (opening the app to ask would
     * start drawing the game, the opposite of quitting), and goes back to the tab's buttons after
     * [CONFIRM_MS] with no answer.
     */
    private fun setConfirming(on: Boolean) {
        handler.removeCallbacks(stopConfirming)
        if (on) handler.postDelayed(stopConfirming, CONFIRM_MS)
        if (confirming == on) return
        confirming = on
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION + slot, build())
    }

    /** The tabs whose scripts run: this one's, and the other slots' from their notifications. */
    private fun scriptsRunning(): Int {
        val others = getSystemService(NotificationManager::class.java).activeNotifications.count {
            it.id != NOTIFICATION + slot && it.id in NOTIFICATION + 1..NOTIFICATION + SLOTS &&
                it.notification.extras.getBoolean(EXTRA_RUNNING)
        }
        return others + if (running) 1 else 0
    }

    /**
     * Quit Turu: every tab ends, and nothing comes back by itself (Android starts a slot that it
     * killed again, `START_STICKY`, but not one that was stopped). Swiping Turu out of Recents only
     * closes the window, so before this the only way out was Android's Force stop. The scripts
     * are forgotten first (`restart.rs`), the window closes ([TuruActivity]: a bound slot outlives
     * its stop until it's unbound), then every slot is stopped, this one last; each ends its
     * process in [onDestroy].
     */
    private fun quit() {
        Log.i(TAG, "Slot $slot: Quit Turu")
        handler.removeCallbacks(stopConfirming)
        nativeAction("quit")
        runCatching { quitting().createNewFile() }
        sendBroadcast(Intent(ACTION_QUIT_APP).setPackage(packageName))
        for (other in 1..SLOTS) {
            if (other != slot) stopService(Intent(this, SlotShell.CLASSES[other - 1]))
        }
        stopService(Intent(this, javaClass))
    }

    override fun onDestroy() {
        Log.i(TAG, "Slot $slot: service destroyed")
        handler.removeCallbacks(stopConfirming)
        handler.removeCallbacks(regainLater)
        if (startedEngine) {
            // Its notification goes with the service: the summary loses its line, or goes with the last.
            val manager = getSystemService(NotificationManager::class.java)
            manager.cancel(NOTIFICATION + slot)
            if (quitting().exists()) {
                // Quit Turu ends every slot at once, each in its own process: one that posted the
                // summary again from a notification another was taking down would leave it up for good.
                manager.cancel(NOTIFICATION)
            } else {
                postSummary(without = NOTIFICATION + slot)
            }
        }
        if (instance === this) instance = null
        // Not a crash of OpenGL ES's, for `gl_guard.rs` when its fallback is on: Android 10 and
        // older don't record how a process ended.
        runCatching { nativeAction("closed") }
        wakeLock?.let { lock ->
            if (lock.isHeld) {
                runCatching { nativeWakeLock(false) }
                lock.release()
            }
        }
        wifiLock?.let { lock ->
            runCatching { if (lock.isHeld) lock.release() }
        }
        super.onDestroy()
        // The tab was closed: the process is only its engine, which would otherwise keep playing
        // (logged in) until Android reclaims the process. Ended with an exit status, not
        // `Process.killProcess`: Android records a SIGKILL as a kill by the system (`SIGNALED`,
        // status 9), which CrashReports then sent to Sentry for every closed tab (TURU-ANDROID-C);
        // an exit with status 0 is `EXIT_SELF`, which it leaves out. `halt`, as the kill did, runs
        // no shutdown hooks that could hold the process up. One that started no engine
        // ([startedEngine]) says so, for `lastExit` to look past it at how the tab ended.
        Runtime.getRuntime().halt(if (startedEngine) 0 else CrashReports.EXIT_NOT_STARTED)
    }

    /**
     * Always returns [messenger]'s binder, even while [startedEngine] is false. Returning `null`
     * causes Android to permanently cache `onNullBinding` for this `Service` instance, so a later
     * foreground `onStartCommand` that promotes the same instance could never be bound by
     * [SlotShell]. Pre-start messages are gated on [startedEngine] in [messenger].
     */
    override fun onBind(intent: Intent?): IBinder = messenger.binder

    private fun startForegroundSafe(id: Int, notification: Notification): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Api31.startForegroundSafe(this, id, notification, slot)
        } else {
            try {
                startForeground(id, notification)
                true
            } catch (e: IllegalStateException) {
                Log.w(TAG, "Slot $slot: startForeground failed: $e")
                false
            } catch (e: SecurityException) {
                Log.w(TAG, "Slot $slot: startForeground refused: $e")
                false
            }
        }

    /** The tries left to be a foreground service again after [renewForeground] was refused. */
    private var regainsLeft = 0

    /** Refused, and not a foreground service again yet. */
    private var lostForeground = false
    private val regainLater = Runnable { regainForeground() }

    /**
     * Stops being a foreground service and starts again at once, its notification staying up, for
     * [SlotShell.leaveSmallCores]. Whether it's one again: when Android refuses, it's asked again
     * for a while, and whenever the app comes to the screen ([MSG_ON_SCREEN]) or starts the slot, or
     * the phone would stop the tab in the background. Off screen, where it may well refuse, nothing
     * is given up.
     */
    private fun renewForeground(): Boolean {
        if (!appOnScreen) return false
        stopForeground(STOP_FOREGROUND_DETACH)
        return startRegaining()
    }

    private fun startRegaining(): Boolean {
        regainsLeft = REGAINS
        return regainForeground()
    }

    private fun regainForeground(): Boolean {
        handler.removeCallbacks(regainLater)
        if (startForegroundSafe(NOTIFICATION + slot, build())) {
            lostForeground = false
            return true
        }
        lostForeground = true
        if (--regainsLeft > 0) handler.postDelayed(regainLater, REGAIN_MS)
        return false
    }

    /**
     * Android's memory levels for this slot's process (each process gets its own): the engine frees
     * what it can spare, as the app's service does.
     */
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (startedEngine) nativeTrimMemory(level)
    }

    /** The notification: the tab's script and state, grouped with the other tabs'; a tap opens Turu. */
    private fun build(): Notification {
        val open = PendingIntent.getActivity(
            this,
            slot,
            Intent(this, TuruActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentIntent(open)
            .setGroup(GROUP)
            .setOngoing(true)
            // For the other slots' Quit Turu, which counts the scripts running ([scriptsRunning]).
            .addExtras(Bundle().apply { putBoolean(EXTRA_RUNNING, running) })
        if (confirming) {
            val count = scriptsRunning()
            val ask = if (count == 0) {
                "No scripts are currently running."
            } else if (count == 1) {
                "1 tab is running a script. Quitting will stop it and log out."
            } else {
                "$count tabs are running scripts. Quitting will stop them and log out."
            }
            return builder
                .setContentTitle("Quit Turu?")
                .setContentText(ask)
                .setStyle(Notification.BigTextStyle().bigText(ask))
                .addAction(Notification.Action.Builder(null, "Quit", action(ACTION_QUIT_NOW, 6)).build())
                .addAction(Notification.Action.Builder(null, "Keep running", action(ACTION_QUIT_CANCEL, 7)).build())
                .build()
        }
        builder.setContentTitle(title).setContentText(text).setStyle(Notification.BigTextStyle().bigText(text))
        // Pause/Resume and Stop while the tab's script runs, Start while it can start; Start again
        // while it's held after kills for memory. Then Quit Turu, on every tab's notification (the
        // group's summary shows no buttons).
        if (held) {
            builder.addAction(Notification.Action.Builder(null, "Start again", action(ACTION_START_AGAIN, 4)).build())
        } else if (running) {
            builder.addAction(
                Notification.Action.Builder(null, if (paused) "Resume" else "Pause", action(ACTION_PAUSE, 1)).build(),
            )
            builder.addAction(Notification.Action.Builder(null, "Stop", action(ACTION_STOP, 2)).build())
        } else if (startable) {
            builder.addAction(Notification.Action.Builder(null, "Start", action(ACTION_START, 3)).build())
        }
        builder.addAction(Notification.Action.Builder(null, "Quit Turu", action(ACTION_QUIT, 5)).build())
        return builder.build()
    }

    /** Marks a Quit Turu under way, for every slot's [onDestroy]; gone when a slot starts again. */
    private fun quitting() = java.io.File(filesDir, "quitting")

    /** A button's intent to this slot's service (each slot's codes apart). */
    private fun action(action: String, code: Int): PendingIntent {
        val intent = Intent(this, javaClass).setAction(action)
        return PendingIntent.getService(this, code + 10 * slot, intent, PendingIntent.FLAG_IMMUTABLE)
    }

    /**
     * The group's summary, one line per tab, which Android shows over the tabs' notifications
     * (collapsed, it's the one row). Every slot posts it again after its own changes, from the
     * notifications the app has up (all the slots', whichever process posted them): it needs no
     * state shared between the slots. `without`: a notification going away. With no tab left, the
     * summary goes too.
     */
    private fun postSummary(without: Int = 0) {
        val manager = getSystemService(NotificationManager::class.java)
        val mine = NOTIFICATION + slot
        // The other slots' from Android (this one's just posted may not be listed yet: its own
        // title and text instead).
        val tabs = manager.activeNotifications
            .filter { it.id != mine && it.id in NOTIFICATION + 1..NOTIFICATION + SLOTS }
            .associate { tab ->
                val extras = tab.notification.extras
                tab.id to (
                    extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty() to
                        extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
                    )
            }
            .toMutableMap()
        if (without != mine) tabs[mine] = title to text
        if (tabs.isEmpty()) {
            manager.cancel(NOTIFICATION)
            return
        }
        // The text names the tab ("dod is in game, ..."); the title is the app's ("Turu").
        val lines = tabs.toSortedMap().values.map { (title, text) ->
            text.lineSequence().firstOrNull().orEmpty().ifEmpty { title }
        }
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, TuruActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val count = if (tabs.size == 1) "1 tab" else "${tabs.size} tabs"
        val style = Notification.InboxStyle().setSummaryText(count)
        lines.forEach { style.addLine(it) }
        val summary = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Turu")
            .setContentText(lines.joinToString(" · "))
            .setStyle(style)
            .setContentIntent(open)
            .setGroup(GROUP)
            .setGroupSummary(true)
            // The tabs' own notifications say what changed; the summary never makes a sound.
            .setGroupAlertBehavior(Notification.GROUP_ALERT_CHILDREN)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .build()
        manager.notify(NOTIFICATION, summary)
    }

    /**
     * Holds [wakeLock] while [awake] (active background work or relogin), and [wifiLock]
     * (`WIFI_MODE_FULL_LOW_LATENCY`) only while [awake] and [appOnScreen] (Android 10+ ignores
     * low-latency Wi-Fi locks off screen, and holding them in background triggers OEM power
     * killers). Main thread only.
     */
    private fun updateLocks() {
        if (instance !== this) return
        wakeLock?.let { lock ->
            // What it really is, for the freeze check: `awake` only asks for it. Released, the phone
            // may sleep at once, so that's said first.
            if (awake && !lock.isHeld) {
                lock.acquire()
                nativeWakeLock(true)
            } else if (!awake && lock.isHeld) {
                nativeWakeLock(false)
                lock.release()
            }
        }
        val wantWifi = awake && appOnScreen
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

    private fun show(title: String, text: String, running: Boolean, paused: Boolean, startable: Boolean, awake: Boolean, held: Boolean) {
        this.held = held
        this.title = title
        this.text = text
        this.running = running
        this.paused = paused
        this.startable = startable
        this.awake = awake
        updateLocks()
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION + slot, build())
        postSummary()
    }

    /** The shell that last bound, watched so that its death lets the surface go. */
    private var shellBinder: IBinder? = null

    /** Told of the death of [binder]'s shell, on a Binder thread: carried out on the main one, in order with a new shell's messages. */
    private inner class ShellDeath(private val binder: IBinder) : IBinder.DeathRecipient {
        override fun binderDied() {
            handler.post {
                // A new shell bound meanwhile: what's on screen and the surface are its own.
                if (shellBinder == binder) shellGone()
            }
        }
    }

    /** No shell any more: nothing is on screen, and its surface goes. */
    private fun shellGone() {
        Log.w(TAG, "Slot $slot: the shell died; letting its surface go")
        shellBinder = null
        shellDeath = null
        shell = null
        appOnScreen = false
        if (!startedEngine) return
        nativeOnScreen(false)
        updateLocks()
        // Nobody waits for the answer.
        nativeDetach(0)
    }

    /** Whether the app is on screen, as `msg`'s shell says: heard only while it's the one bound, not from one that died. */
    private fun heardOnScreen(msg: Message): Boolean {
        if (shellBinder == null || msg.replyTo?.binder != shellBinder) return false
        appOnScreen = msg.data.getBoolean("on")
        return true
    }

    private var shellDeath: ShellDeath? = null

    /** Keeps `replyTo` as the shell to send to, and watches it. */
    private fun watchShell(replyTo: Messenger?) {
        val binder = replyTo?.binder ?: return
        shell = replyTo
        if (binder == shellBinder) return
        shellDeath?.let { runCatching { shellBinder?.unlinkToDeath(it, 0) } }
        try {
            val death = ShellDeath(binder)
            binder.linkToDeath(death, 0)
            shellBinder = binder
            shellDeath = death
        } catch (e: android.os.RemoteException) {
            Log.w(TAG, "Slot $slot: the new shell is gone already: $e")
            // (Also of the one before it, whose death is no longer watched.)
            shellGone()
        }
    }

    /** Keeps the shell's request `msg` for its answer ([answered]); its ID. */
    private fun ask(msg: Message): Int {
        val id = requestIds.incrementAndGet()
        requests[id] = Request(msg.what, msg.arg2, msg.replyTo)
        return id
    }

    /** Tells the shell this slot is bound before `completeStartup()` ran (needs foreground promotion). */
    private fun notifyPreStart(replyTo: Messenger?) {
        try {
            replyTo?.send(Message.obtain(null, MSG_PRE_START, slot, 0))
        } catch (e: Exception) {
            Log.w(TAG, "Slot $slot: couldn't report pre-start state to the shell: $e")
        }
    }

    private val messenger = Messenger(object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) {
            if (!startedEngine) {
                if (msg.what == MSG_HELLO || msg.what == MSG_ASK_READY) {
                    watchShell(msg.replyTo)
                    // Android delivers the start that comes with this binding just after it, or just
                    // before: only then is it known whether the engine starts.
                    val replyTo = msg.replyTo
                    handler.postDelayed({ if (!startedEngine) notifyPreStart(replyTo) }, PRE_START_GRACE_MS)
                } else if (msg.what == MSG_ATTACH) {
                    watchShell(msg.replyTo)
                } else if (msg.what == MSG_ON_SCREEN) {
                    heardOnScreen(msg)
                }
                answer(msg.what, msg.arg2, msg.replyTo, preStartSlotMessageReply(msg.what))
                return
            }
            // The engine takes the surface and lets it go when it gets to it: [answered] then. Both
            // from this thread, which keeps their order.
            if (msg.what == MSG_DETACH) {
                nativeDetach(ask(msg))
                return
            }
            if (msg.what == MSG_ATTACH) {
                val data = msg.data
                data.classLoader = Surface::class.java.classLoader
                val surface = BundleCompat.getParcelable(data, "surface", Surface::class.java)
                if (surface == null || !surface.isValid) {
                    answer(MSG_ATTACH, msg.arg2, msg.replyTo, 0)
                } else {
                    watchShell(msg.replyTo)
                    nativeAttach(surface, data.getFloat("density"), ask(msg))
                }
                return
            }
            val answer = when (msg.what) {
                MSG_HELLO -> {
                    watchShell(msg.replyTo)
                    nativeShellBound()
                    1
                }
                MSG_ASK_READY -> {
                    watchShell(msg.replyTo)
                    nativeAskReady()
                    1
                }
                MSG_TO_CLIENT -> {
                    msg.data.getString("json")?.let { nativeFromShell(it) }
                    1
                }
                MSG_RESIZE -> {
                    nativeResize()
                    1
                }
                MSG_ON_SCREEN -> {
                    if (heardOnScreen(msg)) {
                        nativeOnScreen(appOnScreen)
                        updateLocks()
                        if (appOnScreen && lostForeground) startRegaining()
                    }
                    1
                }
                MSG_RENEW_FOREGROUND -> if (renewForeground()) 1 else 0
                MSG_TOUCH -> {
                    val data = msg.data
                    val kinds = data.getIntArray("kinds") ?: IntArray(0)
                    val ids = data.getIntArray("ids") ?: IntArray(0)
                    val xs = data.getFloatArray("xs") ?: FloatArray(0)
                    val ys = data.getFloatArray("ys") ?: FloatArray(0)
                    for (i in kinds.indices) nativeTouch(kinds[i], ids[i], xs[i], ys[i])
                    1
                }
                else -> -1
            }
            answer(msg.what, msg.arg2, msg.replyTo, answer)
        }
    })

    @RequiresApi(Build.VERSION_CODES.S)
    private object Api31 {
        @DoNotInline
        fun startForegroundSafe(service: Service, id: Int, notification: Notification, slot: Int): Boolean = try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                service.startForeground(id, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
            } else {
                service.startForeground(id, notification)
            }
            true
        } catch (e: ForegroundServiceStartNotAllowedException) {
            Log.w(TAG, "Slot $slot: Android blocked foreground restart in background: $e")
            false
        } catch (e: IllegalStateException) {
            Log.w(TAG, "Slot $slot: startForeground failed: $e")
            false
        } catch (e: SecurityException) {
            Log.w(TAG, "Slot $slot: startForeground refused: $e")
            false
        }
    }

    companion object {
        const val TAG = "turu-slots"
        private const val CHANNEL = "turu-slots"
        private const val GROUP = "turu-tabs"
        internal const val ACTION_START = "com.muktiarafi.turu.slot.START"
        internal const val ACTION_STOP = "com.muktiarafi.turu.slot.STOP"
        internal const val ACTION_PAUSE = "com.muktiarafi.turu.slot.PAUSE"
        internal const val ACTION_START_AGAIN = "com.muktiarafi.turu.slot.START_AGAIN"
        internal const val ACTION_QUIT = "com.muktiarafi.turu.slot.QUIT"
        internal const val ACTION_QUIT_NOW = "com.muktiarafi.turu.slot.QUIT_NOW"
        internal const val ACTION_QUIT_CANCEL = "com.muktiarafi.turu.slot.QUIT_CANCEL"

        /** Quit Turu, to the window ([TuruActivity] closes), broadcast within the app. */
        const val ACTION_QUIT_APP = "com.muktiarafi.turu.QUIT"

        /** In each slot's notification: its tab's script runs. */
        private const val EXTRA_RUNNING = "com.muktiarafi.turu.running"

        /** How long Quit Turu's question stays in the notification unanswered. */
        private const val CONFIRM_MS = 10_000L

        /** How long a slot bound without an engine waits for its start before it tells the shell there's none. */
        private const val PRE_START_GRACE_MS = 1_000L

        /** The group summary's notification ID; each slot's is this plus its slot. */
        private const val NOTIFICATION = 100

        private const val SLOTS = SlotShell.SLOTS
        const val MSG_ATTACH = 1
        const val MSG_DETACH = 2
        const val MSG_RESIZE = 3
        const val MSG_TOUCH = 4
        const val MSG_HELLO = 6
        const val MSG_TO_CLIENT = 7
        const val MSG_TO_SHELL = 8

        /** The app's activity came to the screen or left it (`on` in the data): for [Alerts]. */
        const val MSG_ON_SCREEN = 9

        /** Sent to the shell when `MSG_HELLO` arrives before `completeStartup()` ran (arg1 = slot). */
        const val MSG_PRE_START = 10

        /** Has the slot say hello again if its engine is up: nothing otherwise, while it starts. */
        const val MSG_ASK_READY = 11

        /** Has the slot stop its foreground service and start it again; answered with whether it did. */
        const val MSG_RENEW_FOREGROUND = 12

        /** How often, and how many times, a slot asks to be a foreground service again ([renewForeground]). */
        private const val REGAIN_MS = 1_000L
        private const val REGAINS = 10

        /** Each slot's alerts are numbered from this times its slot, apart from the others'. */
        private const val ALERT_IDS = 100_000

        /** A request of the shell's that the engine answers: its kind, the shell's token, and who asked. */
        private class Request(val what: Int, val token: Int, val replyTo: Messenger?)

        private val requests = ConcurrentHashMap<Int, Request>()
        private val requestIds = AtomicInteger()

        /** The answer to request `id` ([ask]), from `window.rs`, on any thread. */
        @JvmStatic
        fun answered(id: Int, answer: Int) {
            val request = requests.remove(id) ?: return
            answer(request.what, request.token, request.replyTo, answer)
        }

        /** Answers a shell's request with `answer`, when it waits for one (its `token`, from arg2). */
        private fun answer(what: Int, token: Int, replyTo: Messenger?, answer: Int) {
            if (token == 0) return
            try {
                replyTo?.send(Message.obtain(null, what, answer, token))
            } catch (e: Exception) {
                Log.w(TAG, "Couldn't answer the shell: $e")
            }
        }

        /** Whether the app is on screen, as the shell last said (false without a shell). */
        @Volatile
        private var appOnScreen = false

        /** This process's slot service (one per process). */
        @Volatile
        private var instance: SlotService? = null

        /** The shell's messenger, while one is bound. */
        @Volatile
        private var shell: Messenger? = null

        init {
            System.loadLibrary("turu_android")
        }

        /** A message for the shell (`turu_frontend::shell`), dropped while none is bound. Called from Rust. */
        @JvmStatic
        fun toShell(json: String) {
            val to = shell ?: return
            val slot = instance?.slot ?: return
            val message = Message.obtain(null, MSG_TO_SHELL, slot, 0).apply {
                data = Bundle().apply { putString("json", json) }
            }
            try {
                to.send(message)
            } catch (e: Exception) {
                Log.w(TAG, "Slot $slot: couldn't reach the shell: $e")
            }
        }

        /**
         * Puts `text` on the clipboard (egui's Copy, the game's Ctrl+C). Android lets any of the app's
         * processes use it while the app has the focus. Called from Rust.
         */
        @JvmStatic
        fun copyText(text: String) {
            val service = instance ?: return
            Handler(Looper.getMainLooper()).post {
                service.getSystemService(ClipboardManager::class.java)
                    .setPrimaryClip(ClipData.newPlainText("Turu", text))
            }
        }

        /** The clipboard's text, or null when it holds none (the game's Ctrl+V). Called from Rust. */
        @JvmStatic
        fun clipText(): String? {
            val service = instance ?: return null
            val clip = service.getSystemService(ClipboardManager::class.java).primaryClip ?: return null
            if (clip.itemCount < 1) return null
            return clip.getItemAt(0).coerceToText(service)?.toString()
        }

        /**
         * The tab's notification: [running] and [paused] are its script's (Pause and Stop act on
         * it), [startable] says its loaded script can start (Start), [awake] whether the CPU stays
         * awake in the background (active work or relogin; low-latency Wi-Fi lock is held only
         * while on screen), [held] that it came back held after kills for memory (Start again).
         * Called from Rust.
         */
        @JvmStatic
        fun status(title: String, text: String, running: Boolean, paused: Boolean, startable: Boolean, awake: Boolean, held: Boolean) {
            val service = instance ?: return
            Handler(Looper.getMainLooper()).post { service.show(title, text, running, paused, startable, awake, held) }
        }

        @JvmStatic
        private external fun nativeAction(action: String)

        @JvmStatic
        private external fun nativeMayStart(filesDir: String, slot: Int, exitTime: Long, exitReason: Int, exitStatus: Int): Boolean

        @JvmStatic
        private external fun nativeStartSlot(context: Context, filesDir: String, slot: Int, exitTime: Long, exitReason: Int, exitStatus: Int)

        @JvmStatic
        private external fun nativeShellBound()

        @JvmStatic
        private external fun nativeAskReady()

        @JvmStatic
        private external fun nativeFromShell(json: String)

        @JvmStatic
        private external fun nativeAttach(surface: Surface, density: Float, id: Int)

        @JvmStatic
        private external fun nativeDetach(id: Int)

        @JvmStatic
        private external fun nativeResize()

        @JvmStatic
        private external fun nativeTouch(kind: Int, id: Int, x: Float, y: Float)

        @JvmStatic
        private external fun nativeTrimMemory(level: Int)

        @JvmStatic
        private external fun nativeOnScreen(on: Boolean)

        @JvmStatic
        private external fun nativeWakeLock(held: Boolean)
    }
}

class Slot1Service : SlotService(1)

class Slot2Service : SlotService(2)

class Slot3Service : SlotService(3)

class Slot4Service : SlotService(4)

class Slot5Service : SlotService(5)

class Slot6Service : SlotService(6)

class Slot7Service : SlotService(7)

class Slot8Service : SlotService(8)

class Slot9Service : SlotService(9)

class Slot10Service : SlotService(10)

class Slot11Service : SlotService(11)

class Slot12Service : SlotService(12)

class Slot13Service : SlotService(13)

class Slot14Service : SlotService(14)

class Slot15Service : SlotService(15)

class Slot16Service : SlotService(16)

class Slot17Service : SlotService(17)

class Slot18Service : SlotService(18)

class Slot19Service : SlotService(19)

class Slot20Service : SlotService(20)

/** What a start does in a slot whose engine isn't started ([preStartCommand]). */
internal enum class PreStartCommand { START, QUIT, NONE }

/**
 * [SlotService.onStartCommand] in a slot whose engine isn't started. Android's own restart (without
 * an intent) leaves it so, and so do a notification's buttons for an engine that runs: that one is
 * gone. The shell's start (no action), Start and Start again start it.
 */
internal fun preStartCommand(hasIntent: Boolean, action: String?): PreStartCommand = when {
    !hasIntent -> PreStartCommand.NONE
    action == SlotService.ACTION_QUIT || action == SlotService.ACTION_QUIT_NOW -> PreStartCommand.QUIT
    action == SlotService.ACTION_STOP || action == SlotService.ACTION_PAUSE || action == SlotService.ACTION_QUIT_CANCEL -> PreStartCommand.NONE
    else -> PreStartCommand.START
}

/**
 * Whether a slot's engine may start as its service is created, before it's known who asked.
 * [counted]: `nativeMayStart`'s answer, from the failures and kills in the data folder. A failure
 * that couldn't be written there is in Android's record of [lastExit] (Android 11 and later).
 */
internal fun restartMayStartEngine(counted: Boolean, lastExit: CrashReports.ProcessExit?): Boolean =
    counted && !(lastExit?.reason == ApplicationExitInfo.REASON_EXIT_SELF && lastExit.status == CrashReports.EXIT_INIT_UNCOUNTED)

/**
 * Immediate reply code for a [SlotService] message arriving before `completeStartup()` runs
 * (for example, while an instance without an engine awaits foreground promotion in
 * `onStartCommand`). Keeps `MSG_ATTACH` unaccepted (`0`) so the shell retries once the engine
 * starts, renews no foreground service (`0`) where there's none yet, answers `MSG_DETACH` immediately (`1`) because no surface is attached yet, and never
 * touches native engine entry points before `nativeStartSlot`.
 */
internal fun preStartSlotMessageReply(what: Int): Int = when (what) {
    SlotService.MSG_ATTACH, SlotService.MSG_RENEW_FOREGROUND -> 0
    SlotService.MSG_DETACH,
    SlotService.MSG_HELLO,
    SlotService.MSG_ASK_READY,
    SlotService.MSG_TO_CLIENT,
    SlotService.MSG_RESIZE,
    SlotService.MSG_ON_SCREEN,
    SlotService.MSG_TOUCH,
    -> 1
    else -> -1
}
