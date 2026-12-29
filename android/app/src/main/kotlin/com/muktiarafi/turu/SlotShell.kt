package com.muktiarafi.turu

import android.app.ActivityManager
import android.app.ForegroundServiceStartNotAllowedException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import androidx.annotation.DoNotInline
import androidx.annotation.RequiresApi
import com.muktiarafi.turu.models.ActivityMessage
import com.muktiarafi.turu.models.Answered
import com.muktiarafi.turu.models.FieldId
import com.muktiarafi.turu.models.ShellAction
import com.muktiarafi.turu.models.SlotMessage
import com.muktiarafi.turu.models.TabRequest
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/**
 * Process tabs (docs/TAB_PROCESSES_PROPOSAL.md, M3): the activity as the shell over the slots
 * ([SlotService]). The tab list and what to do
 * are the Rust side's (`slot_shell.rs`): each call answers with actions (start, stop or show a slot,
 * send it a message), carried out here. Here: binding the slots, handing the surface to the slot on
 * screen (taken back first from the one before, once it says it let go), touches to it, and the
 * slots' messages passed on. Debugging: `adb shell am start -n com.muktiarafi.turu/.TuruActivity`
 * with `--ei slot N` (show), `--ei openTab 1` (a new tab at the login screen) or `--ei closeTab N`.
 */
class SlotShell(private val activity: TuruActivity, private val view: SurfaceView, private val density: Float) {
    private val context: Context = activity
    /** The slot on screen (0 before the first is shown). */
    private var current = 0

    /** The slot to show: [current] once the surface has moved there. */
    private var target = 0

    /** The surface and detach-handover latches, kept pure for JVM unit tests ([SlotHandoverLatch]). */
    private val handover = SlotHandoverLatch()
    private val handingToken: Int get() = handover.handingToken
    private val handingSlot: Int get() = handover.handingSlot
    private var handingStarted = 0L

    private val main = Handler(Looper.getMainLooper())
    private val messengers = ConcurrentHashMap<Int, Messenger>()
    private val bound = mutableSetOf<Int>()
    /** The slot currently holding [important] (`0` when none). */
    private var importantBound = 0
    /** Tracks disconnected-slot recovery and bounded surface-attach retries. */
    private val recovery = SlotRecovery()
    private val recoveryRunnables = mutableMapOf<Int, Runnable>()
    private var attachRetrySlot = 0
    private val attachRetryRunnable = Runnable {
        val slot = attachRetrySlot
        attachRetrySlot = 0
        if (stopped || !activityStarted || !handover.canAttach()) return@Runnable
        if (slot == 0 || slot != current || slot != target || attached != null || handingToken != 0) return@Runnable
        if (!messengers.containsKey(slot)) return@Runnable
        Log.i(SlotService.TAG, "Shell: retrying surface attach to slot $slot")
        attach(slot, timeoutMs = ATTACH_RETRY_TIMEOUT_MS)
    }
    /** Whether the activity is started (between [TuruActivity.onStart] and [TuruActivity.onStop]). */
    private var activityStarted = false
    private val surfaceValid: Boolean get() = handover.surfaceValid
    private val renewingSurface: Boolean get() = handover.renewingSurface
    /** Sync [detach] requests that timed out waiting (token -> slot); a late reply clears [attached]. */
    private val timedOutDetaches = mutableMapOf<Int, Int>()

    /** The slot drawing in the surface; the "starting" overlay shows while it's none (or not up yet). */
    private var attached: Int? = null
        set(value) {
            field = value
            updateOverlay()
        }

    /** The slots whose engine is up (they said hello with their control API). */
    private val ready = mutableSetOf<Int>()

    /** The text fields above the keyboard shown for the slot on screen ([GAME], [UI]). */
    private val fields = mutableSetOf<FieldId>()

    /** The window's keyboard height and cutout sides, for the slots' layout (`insets`). */
    private var insets = Triple(0, 0, 0)

    /**
     * What shows where the game goes while no slot draws there, with Try again for one that doesn't
     * start. Among the shell's own views ([ShellScreens.attach]): above the headless cockpit.
     */
    internal val overlay = TabOverlay(context, density) { retryTab() }
    private var stopped = false

    // Answers and the slots' messages come on a thread of their own: the main thread waits for answers.
    private val replies = HandlerThread("Turu Shell").apply { start() }
    private val waiting = ConcurrentHashMap<Int, Pair<CountDownLatch, IntArray>>()
    private val tokens = AtomicInteger()

    /**
     * Where slot [slot]'s process sends its messages and answers. Each process gets one of its own:
     * what the last one said (a hello still queued as it ended) isn't the next one's.
     */
    private inner class Replies(private val slot: Int, private val generation: Int) : Handler(replies.looper) {
        /** On the main thread, unless the shell gave up on that process meanwhile. */
        private fun toMain(work: () -> Unit) {
            main.post { if (!stopped && generation == generations[slot]) work() }
        }

        override fun handleMessage(msg: Message) {
            if (msg.what == SlotService.MSG_PRE_START) {
                toMain { onSlotPreStart(slot) }
                return
            }
            if (msg.what == SlotService.MSG_TO_SHELL) {
                val json = msg.data.getString("json") ?: return
                toMain { run(nativeFromSlot(slot, json)) }
                return
            }
            val waited = waiting.remove(msg.arg2)
            if (waited != null) {
                waited.second[0] = msg.arg1
                waited.first.countDown()
            } else if (msg.what == SlotService.MSG_DETACH) {
                val (token, answer) = msg.arg2 to msg.arg1
                main.post { if (!stopped) detached(token, answer) }
            }
        }
    }

    /** How many of each slot's processes the shell has given up on ([forgetProcess]). */
    private val generations = IntArray(SLOTS + 1)
    private val replyTos = mutableMapOf<Int, Messenger>()

    private fun replyTo(slot: Int): Messenger = replyTos.getOrPut(slot) { Messenger(Replies(slot, generations[slot])) }

    /** [slot]'s process is gone, or told to end: nothing it still says counts. */
    private fun forgetProcess(slot: Int) {
        generations[slot]++
        replyTos.remove(slot)
    }

    private val connections = (1..SLOTS).associateWith { slot ->
        object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName, binder: IBinder) {
                if (stopped || !recovery.isOpen(slot)) {
                    if (bound.remove(slot)) runCatching { context.unbindService(this) }
                    return
                }
                cancelRecovery(slot)
                recovery.onConnected(slot, SystemClock.elapsedRealtime())
                scheduleReadyCheck()
                val messenger = Messenger(binder)
                messengers[slot] = messenger
                if (current == slot && importantBound != slot) {
                    bindImportant(slot)
                }
                Log.i(SlotService.TAG, "Shell: slot $slot bound")
                // It answers with its hello (a message to the shell).
                send(slot, SlotService.MSG_HELLO)
                sendOnScreen(slot)
                updateOverlay()
            }

            override fun onServiceDisconnected(name: ComponentName) {
                handleSlotDisconnected(slot, bindingDead = false, reason = "disconnected (its process died)")
            }

            override fun onBindingDied(name: ComponentName) {
                handleSlotDisconnected(slot, bindingDead = true, reason = "binding died")
            }

            override fun onNullBinding(name: ComponentName) {
                handleSlotDisconnected(slot, bindingDead = true, reason = "returned null binding")
            }
        }
    }

    /** The binding that marks the slot on screen as important to the shell. */
    private val important = (1..SLOTS).associateWith { slot ->
        object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName, binder: IBinder) {}
            override fun onServiceDisconnected(name: ComponentName) {}
            override fun onBindingDied(name: ComponentName) {
                if (importantBound == slot) unbindImportant()
            }

            override fun onNullBinding(name: ComponentName) {
                if (importantBound == slot) unbindImportant()
            }
        }
    }

    fun start(filesDir: String) {
        Thermal.start(context)
        updateOverlay()
        view.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                handover.onSurfaceCreated()
                main.removeCallbacks(hideForRenew)
                main.removeCallbacks(renewFallback)
                handOver()
            }

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                if (attached != null && attached == current) send(current, SlotService.MSG_RESIZE) else handOver()
            }

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                handover.onSurfaceDestroyed()
                main.removeCallbacks(hideForRenew)
                main.removeCallbacks(renewFallback)
                cancelAttachRetry()
                detach()
            }
        })
        CrashUploads.syncWithSettings()
        run(nativeShellStart(filesDir))
    }

    fun stop() {
        stopped = true
        activityStarted = false
        clearHanding()
        timedOutDetaches.clear()
        cancelAllRecoveries()
        cancelAttachRetry()
        main.removeCallbacks(readyCheck)
        recovery.onStopAll()
        main.removeCallbacks(hideForRenew)
        main.removeCallbacks(showRenewedSurface)
        main.removeCallbacks(renewFallback)
        stopThermal()
        for (slot in bound.toList()) {
            bound.remove(slot)
            runCatching { context.unbindService(connections.getValue(slot)) }
        }
        unbindImportant()
        replies.quitSafely()
    }

    /** Asks the shell as if the slot on screen had (the tab list's, the adb controls). */
    fun asShown(request: TabRequest) {
        run(nativeFromSlot(current, SHELL_JSON.encodeToString(TabRequest.JsonSerializer, request)))
        if (request is TabRequest.select_tab) {
            nudgeTab(request.id.toInt())
        }
    }

    /** Asks every slot up for its process reading; each answers as a [ShellAction.usage]. */
    fun askUsage() {
        if (!stopped) run(nativeAskUsage())
    }

    /** Asks every slot up for its last hour; each answers as a [ShellAction.usage_hour]. */
    fun askUsageHour() {
        if (!stopped) run(nativeAskUsageHour())
    }

    /** A message to every slot up. */
    fun toAll(message: SlotMessage) {
        for (slot in messengers.keys) send(slot, message)
    }

    /** A message to the slot on screen. */
    fun toShown(message: SlotMessage) {
        send(current, message)
    }

    /** A message to slot [slot], whether it's on screen or not. */
    fun toSlot(slot: Int, message: SlotMessage) {
        send(slot, message)
    }

    /** Actions the Rust side sent of its own (keys for the slot on screen), on the main thread. */
    fun actions(actions: String) {
        if (!stopped) run(actions)
    }

    /** Actions an answer of the Rust side's carried (the native Accounts'), on the main thread. */
    fun actions(actions: List<ShellAction>) {
        if (!stopped) run(actions)
    }

    /** Carries out the Rust side's actions (`native_shell::ShellAction`, as JSON), in order. */
    private fun run(actions: String) {
        val list = runCatching { SHELL_JSON.decodeFromString(ListSerializer(ShellAction.JsonSerializer), actions) }
            .onFailure { Log.e(SlotService.TAG, "The shell's actions don't decode: $it") }
            .getOrNull() ?: return
        run(list)
    }

    private fun run(actions: List<ShellAction>) {
        for (action in actions) {
            when (action) {
                is ShellAction.start -> startSlot(action.slot.toInt())
                is ShellAction.stop -> stopSlot(action.slot.toInt())
                is ShellAction.show -> show(action.slot.toInt())
                is ShellAction.hide -> hide()
                // A `ToClient` the Rust side wrote: passed on as it is.
                is ShellAction.send -> sendJson(action.slot.toInt(), action.json)
                is ShellAction.hello -> noteReady(action.slot.toInt(), action.ready)
                is ShellAction.activity -> forActivity(action.slot.toInt(), action.message)
                // The native Tabs item and panel (`slots::NativeTabs`).
                is ShellAction.tabs -> activity.screens.tabs(action.tabs)
                // A tab's process reading, for Usage (`ToShell::Usage`).
                is ShellAction.usage -> activity.screens.usage.reading(action.slot.toInt(), action.usage.pss?.toLong(), action.usage.cpuMs?.toLong())
                is ShellAction.usage_hour -> activity.screens.usage.hour(
                    action.slot.toInt(),
                    action.minutes.map { ProcReading(it.pss?.toLong(), it.cpuMs?.toLong(), it.atMs.toLong()) },
                )
                // How lightly the tab on screen draws, and the notice as cooling begins.
                is ShellAction.cooling -> activity.screens.cooling(action.level, action.batterySaver, action.notice, action.withdraw)
                // The shell process's updater (`shell_updates.rs`).
                is ShellAction.update -> activity.screens.update(action.update)
            }
        }
    }

    private fun startSlot(slot: Int) {
        if (slot !in 1..SLOTS) return
        val now = SystemClock.elapsedRealtime()
        recovery.onStartSlot(slot, now)
        cancelRecovery(slot)
        val started = startForegroundServiceSafe(slot)
        // Waiving priority: this binding doesn't lift the slot to the activity's importance, so a
        // hidden slot stays at its foreground service's and Android stops it before the one on
        // screen, which `important` lifts. Never bind with BIND_AUTO_CREATE when starting the
        // foreground service failed, or Android creates a doomed background instance.
        var boundOk = false
        if (started) {
            if (bound.add(slot)) {
                boundOk = bindConnection(slot)
                if (!boundOk) bound.remove(slot)
            } else {
                boundOk = true
            }
        }
        if (!started || !boundOk) {
            recovery.onInitialBindFailed(slot, foreground = activityStarted)?.let { delay ->
                scheduleRecovery(slot, delay)
            }
        } else {
            recovery.initialWatchdogDelay(slot, foreground = activityStarted, nowMs = now)?.let { delay ->
                scheduleRecovery(slot, delay)
            }
        }
    }

    private fun stopSlot(slot: Int) {
        if (slot !in 1..SLOTS) return
        cancelRecovery(slot)
        if (attachRetrySlot == slot) cancelAttachRetry()
        recovery.onStopSlot(slot)
        if (attached == slot && !detach()) {
            // Stopped while it still had the surface: the next slot needs a new one.
            attached = null
            if (surfaceValid) renewSurface()
        }
        clearHandingFor(slot)
        timedOutDetaches.values.removeAll { it == slot }
        ready.remove(slot)
        // Unbound first: a bound service isn't destroyed by stopService.
        if (importantBound == slot) unbindImportant()
        if (current == slot) current = 0
        if (bound.remove(slot)) runCatching { context.unbindService(connections.getValue(slot)) }
        messengers.remove(slot)
        forgetProcess(slot)
        ending.remove(slot)
        context.stopService(intent(slot))
        updateOverlay()
        Log.i(SlotService.TAG, "Shell: slot $slot stopped")
    }

    /** Shows `slot`: the surface moves there once the slot on screen has let go of it ([handOver]). */
    private fun show(slot: Int) {
        if (slot !in 1..SLOTS) return
        val switched = slot != target
        if (switched) {
            closeFields()
            activity.screens.close()
            cancelAttachRetry()
            if (target != 0) recovery.clearAttachAttempts(target)
        }
        target = slot
        if (switched && activityStarted && (!messengers.containsKey(slot) || recovery.isDisconnected(slot))) {
            nudgeTab(slot)
        }
        // After the nudge, which starts a tab that was given up on again.
        updateOverlay()
        handOver()
    }

    /** No tab is on screen (0 tabs open): detach the surface, close text fields, clear cooling. */
    private fun hide() {
        closeFields()
        activity.screens.close()
        cancelAttachRetry()
        target = 0
        val prev = attached
        if (prev != null && !detach()) {
            attached = null
            if (surfaceValid) renewSurface()
            clearHandingFor(prev)
        }
        if (handingToken != 0 && !messengers.containsKey(handingSlot)) clearHanding()
        unbindImportant()
        current = 0
        activity.screens.noCooling()
        updateOverlay()
    }

    private fun handleSlotDisconnected(slot: Int, bindingDead: Boolean, reason: String) {
        if (bindingDead && bound.remove(slot)) {
            runCatching { context.unbindService(connections.getValue(slot)) }
        }
        if (bindingDead && importantBound == slot) {
            unbindImportant()
        }
        val wasConnected = messengers.remove(slot) != null
        forgetProcess(slot)
        ready.remove(slot)
        timedOutDetaches.values.removeAll { it == slot }
        if (attachRetrySlot == slot || current == slot) cancelAttachRetry()
        Log.w(SlotService.TAG, "Shell: slot $slot $reason")
        if (slot == current) closeFields()
        if (attached == slot) {
            attached = null
            if (surfaceValid) renewSurface()
        }
        // A slot asked to let go that died instead: let go all the same.
        clearHandingFor(slot)
        if (stopped) return
        if (wasConnected || !bindingDead) {
            run(nativeSlotGone(slot))
        }
        val delay = recovery.onDisconnected(slot, bindingDead = bindingDead, foreground = activityStarted)
        if (delay != null) {
            scheduleRecovery(slot, delay)
        } else if (recovery.isExhausted(slot)) {
            // Exhausted automatic retries (foreground or background): unbind so BIND_AUTO_CREATE
            // does not keep restarting a fatally failing slot behind the shell's back.
            unbind(slot)
        }
        handOver()
        updateOverlay()
    }

    private fun onSlotPreStart(slot: Int) {
        if (stopped || slot !in 1..SLOTS) return
        val delay = recovery.onPreStartBound(slot, foreground = activityStarted)
        if (delay != null) {
            Log.w(SlotService.TAG, "Shell: slot $slot bound before starting; scheduling promotion in $delay ms")
            scheduleRecovery(slot, delay)
        } else if (recovery.isExhausted(slot)) {
            Log.w(SlotService.TAG, "Shell: slot $slot bound before starting; retries exhausted, unbinding")
            messengers.remove(slot)
            ready.remove(slot)
            unbind(slot)
        } else {
            Log.i(SlotService.TAG, "Shell: slot $slot bound before starting in background; will promote on foreground")
        }
        updateOverlay()
    }

    private fun unbind(slot: Int) {
        if (bound.remove(slot)) runCatching { context.unbindService(connections.getValue(slot)) }
        if (importantBound == slot) unbindImportant()
    }

    private fun bindConnection(slot: Int): Boolean =
        runCatching {
            context.bindService(
                intent(slot),
                connections.getValue(slot),
                Context.BIND_AUTO_CREATE or Context.BIND_WAIVE_PRIORITY,
            )
        }.onFailure {
            Log.w(SlotService.TAG, "Shell: bindService failed for slot $slot: $it")
        }.getOrDefault(false)

    private fun bindImportant(slot: Int) {
        if (slot !in 1..SLOTS) return
        if (importantBound == slot) return
        unbindImportant()
        val ok = runCatching {
            context.bindService(
                intent(slot),
                important.getValue(slot),
                Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT,
            )
        }.onFailure {
            Log.w(SlotService.TAG, "Shell: important bindService failed for slot $slot: $it")
        }.getOrDefault(false)
        if (ok) importantBound = slot
    }

    private fun unbindImportant() {
        val prev = importantBound
        if (prev != 0) {
            importantBound = 0
            runCatching { context.unbindService(important.getValue(prev)) }
        }
    }

    private fun startForegroundServiceSafe(slot: Int): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Api31.startForegroundServiceSafe(context, intent(slot), slot)
        } else {
            try {
                context.startForegroundService(intent(slot))
                true
            } catch (e: IllegalStateException) {
                Log.w(SlotService.TAG, "Shell: couldn't start slot $slot service: $e")
                false
            } catch (e: SecurityException) {
                Log.w(SlotService.TAG, "Shell: startForegroundService refused for slot $slot: $e")
                false
            }
        }

    /**
     * Re-starts [slot]'s foreground service and establishes a fresh [connections] binding.
     * Unbinds both [connections] and [important] first so any previously pre-start
     * (`stopSelf`'d) instance drops to 0 bindings and exits cleanly (a healthy `START_STICKY`
     * started service is unaffected), then only binds if `startForegroundService` succeeded.
     */
    private fun rebindAndStart(slot: Int): Boolean {
        if (stopped || slot !in 1..SLOTS || !recovery.isOpen(slot)) return false
        cancelRecovery(slot)
        // Android does not invoke onServiceDisconnected after explicit unbindService(); drop the
        // stale messenger and ready state so handOver() never rebinds or attaches to a dying slot.
        messengers.remove(slot)
        forgetProcess(slot)
        ready.remove(slot)
        unbind(slot)
        val started = startForegroundServiceSafe(slot)
        val boundOk = if (started) {
            bindConnection(slot).also { ok -> if (ok) bound.add(slot) }
        } else {
            false
        }
        if (started && boundOk && current == slot) {
            bindImportant(slot)
        }
        Log.i(SlotService.TAG, "Shell: recovering slot $slot (started=$started, bound=$boundOk)")
        return started && boundOk
    }

    private fun recoverSlotNow(slot: Int) {
        if (stopped || !activityStarted || (messengers.containsKey(slot) && !recovery.isDisconnected(slot))) return
        if (stillEnding(slot)) {
            scheduleRecovery(slot, ENDING_CHECK_MS)
            return
        }
        val now = SystemClock.elapsedRealtime()
        if (!recovery.takeRecoveryAttempt(slot, now)) {
            if (recovery.hasGivenUp(slot, now)) {
                unbind(slot)
                updateOverlay()
            }
            return
        }
        if (rebindAndStart(slot)) {
            // The last attempt has as long to connect as the others: then it's given up on, here again.
            // (A little longer: this delay and [now] go by different clocks.)
            val next = recovery.watchdogDelayAfterAttempt(slot, foreground = activityStarted)
            scheduleRecovery(slot, next ?: (SlotRecovery.CONNECT_WATCHDOG_MS + 100))
        } else {
            recovery.onDisconnected(slot, bindingDead = true, foreground = activityStarted)?.let { delay ->
                scheduleRecovery(slot, delay)
            }
        }
        updateOverlay()
    }

    /** A process [retryTab] stopped, and since when. */
    private class Ending(val pid: Int, val since: Long) {
        /** When it was killed (0: it wasn't). */
        var killedAt = 0L
    }

    private val ending = mutableMapOf<Int, Ending>()

    /**
     * Whether the process [retryTab] stopped is still there: a start now would go to it. It ends as
     * its service is destroyed, on its main thread. One stuck there is killed after a while (Android
     * lets the app end its own processes), and then waited for no longer than [ENDING_KILLED_MS].
     */
    private fun stillEnding(slot: Int): Boolean {
        val process = ending[slot] ?: return false
        val now = SystemClock.elapsedRealtime()
        // Killed before it's given up on, however long nobody looked (the app in the background).
        val over = process.killedAt != 0L && now - process.killedAt >= ENDING_KILLED_MS
        if (over || processOf(slot) != process.pid) {
            ending.remove(slot)
            return false
        }
        if (process.killedAt == 0L && now - process.since >= ENDING_KILL_MS) {
            Log.w(SlotService.TAG, "Shell: slot $slot's process doesn't end; killing it")
            process.killedAt = now
            CrashReports.noteKilledByShell(context, process.pid)
            Process.killProcess(process.pid)
        }
        return true
    }

    /** The ID of [slot]'s process, if it has one: also one that never said anything. */
    private fun processOf(slot: Int): Int? {
        val name = "${context.packageName}:c$slot"
        val running = context.getSystemService(ActivityManager::class.java).runningAppProcesses.orEmpty()
        return running.firstOrNull { it.processName == name }?.pid
    }

    /**
     * Bound isn't started: a slot whose engine hasn't said it's up is asked again, in case its hello
     * was lost, for as long as it takes. It's never restarted for being slow (a scripts update can
     * wait for another tab's, then download): past [SlotRecovery.SLOW_START_MS] the overlay offers it.
     */
    private val readyCheck = object : Runnable {
        override fun run() {
            if (stopped || !activityStarted) return
            val unready = recovery.unready()
            if (unready.isEmpty()) return
            for (slot in unready) send(slot, SlotService.MSG_ASK_READY)
            updateOverlay()
            main.postDelayed(this, SlotRecovery.READY_CHECK_MS)
        }
    }

    private fun scheduleReadyCheck() {
        main.removeCallbacks(readyCheck)
        if (activityStarted && recovery.unready().isNotEmpty()) main.postDelayed(readyCheck, SlotRecovery.READY_CHECK_MS)
    }

    /** The overlay's Try again: the tab to show starts anew, in a new process. */
    private fun retryTab() {
        val slot = target
        if (stopped || slot == 0) return
        val delay = recovery.onRetry(slot, foreground = activityStarted) ?: return
        Log.i(SlotService.TAG, "Shell: trying slot $slot again")
        cancelRecovery(slot)
        cancelAttachRetry()
        val wasConnected = messengers.remove(slot) != null
        processOf(slot)?.let { ending[slot] = Ending(it, SystemClock.elapsedRealtime()) }
        forgetProcess(slot)
        ready.remove(slot)
        timedOutDetaches.values.removeAll { it == slot }
        clearHandingFor(slot)
        if (attached == slot) {
            // Its process ends with the surface: the next one needs a new one.
            attached = null
            if (surfaceValid) renewSurface()
        }
        // Unbound first: a bound service isn't destroyed by stopService, which ends its process.
        unbind(slot)
        context.stopService(intent(slot))
        if (wasConnected) run(nativeSlotGone(slot))
        scheduleRecovery(slot, delay)
        updateOverlay()
    }

    private fun recoverDisconnected(prioritize: Int) {
        val plan = recovery.onForeground(prioritize = prioritize, nowMs = SystemClock.elapsedRealtime())
        for (slot in plan.recoverNow) {
            recoverSlotNow(slot)
        }
        for ((slot, delayMs) in plan.watchdogs) {
            if (!messengers.containsKey(slot)) {
                scheduleRecovery(slot, delayMs)
            }
        }
    }

    private fun scheduleRecovery(slot: Int, delayMs: Long) {
        cancelRecovery(slot)
        val task = Runnable {
            recoveryRunnables.remove(slot)
            recoverSlotNow(slot)
        }
        recoveryRunnables[slot] = task
        Log.i(SlotService.TAG, "Shell: scheduling recovery for slot $slot in $delayMs ms")
        main.postDelayed(task, delayMs)
    }

    private fun cancelRecovery(slot: Int) {
        recoveryRunnables.remove(slot)?.let { main.removeCallbacks(it) }
    }

    private fun cancelAllRecoveries() {
        for (task in recoveryRunnables.values) main.removeCallbacks(task)
        recoveryRunnables.clear()
    }

    /**
     * Tapping a tab (even the one already shown) nudges recovery if its process is disconnected, or
     * retries attaching the surface if a previous attach failed.
     */
    private fun nudgeTab(slot: Int) {
        if (stopped || !activityStarted || slot !in 1..SLOTS) return
        if (recovery.onTabSelected(slot, foreground = activityStarted, nowMs = SystemClock.elapsedRealtime())) {
            recoverSlotNow(slot)
            return
        }
        if (slot == target && attached != slot && messengers.containsKey(slot)) {
            cancelAttachRetry()
            handOver()
        }
    }

    private fun scheduleAttachRetry(slot: Int, answer: Int) {
        cancelAttachRetry()
        val delayMs = recovery.onAttachFailed(slot, timedOut = answer == -2, foreground = activityStarted) ?: run {
            Log.w(SlotService.TAG, "Shell: giving up automatic attach retry for slot $slot (last answer=$answer)")
            return
        }
        attachRetrySlot = slot
        Log.i(SlotService.TAG, "Shell: scheduling surface attach retry for slot $slot in $delayMs ms (answer=$answer)")
        main.postDelayed(attachRetryRunnable, delayMs)
    }

    private fun cancelAttachRetry() {
        attachRetrySlot = 0
        main.removeCallbacks(attachRetryRunnable)
    }

    /** The slot waiting for a file picker's answer (0: none), and its request's ID. */
    private var picking = 0
    private var pickingId = 0u

    /** What only the activity does, for `slot`: its text field, a link, sharing, a picker, an install. */
    private fun forActivity(slot: Int, message: ActivityMessage) {
        when (message) {
            is ActivityMessage.field_show, is ActivityMessage.field_update, is ActivityMessage.field_hide -> field(message)
            is ActivityMessage.open_url -> activity.openUrl(message.url)
            is ActivityMessage.share -> activity.shareText(message.subject, message.text)
            is ActivityMessage.pick_file -> {
                picking = slot
                pickingId = message.id
                activity.openDocument(message.mimeTypes, message.folder)
            }
            is ActivityMessage.save_file -> {
                picking = slot
                pickingId = message.id
                activity.createDocument(message.mimeType, message.fileName)
            }
            is ActivityMessage.install -> install(slot, message.id, message.path)
            is ActivityMessage.prefer_refresh_rate -> activity.preferRefreshRate(message.hz.toFloat())
            // A window the shell has natively, opened in the slot's egui menus.
            is ActivityMessage.open_screen -> activity.screens.openScreen(message.screen.serialName)
            is ActivityMessage.crash_uploads -> CrashUploads.setEnabled(message.on)
        }
    }

    /** The picker's answer, to the slot that asked, by its request's ID. */
    private fun answerPicking(answer: Answered) {
        val (slot, id) = picking to pickingId
        picking = 0
        if (slot != 0) send(slot, SlotMessage.answer(id, answer))
    }

    /** The "open" picker's answer: to the slot that asked. */
    fun documentPicked(path: String?) {
        main.post { answerPicking(Answered.path(path)) }
    }

    /** The "save" picker's answer: to the slot that asked, which writes the file and copies it in. */
    fun documentCreated(uri: String?, path: String?) {
        main.post { answerPicking(Answered.document(uri, path)) }
    }

    /** An update's APK to Android's installer, off the main thread; the outcome goes back to `slot`, by its request's `id`. */
    private fun install(slot: Int, id: UInt, path: String) {
        val installed = { status: Int, message: String? ->
            main.post { send(slot, SlotMessage.answer(id, Answered.installed(status, message))) }
        }
        thread(name = "Turu Install") {
            val error = PackageUpdate.install(activity, path) { status, message -> installed(status, message) }
            if (error != null) installed(2, error)
        }
    }

    /** The slot on screen's text field above the keyboard: shown, updated or hidden. */
    private fun field(message: ActivityMessage) {
        when (message) {
            is ActivityMessage.field_show -> {
                val (text, start, end) = Triple(message.text, message.start.toInt(), message.end.toInt())
                fields.add(message.field)
                if (message.field == GAME) {
                    activity.showGameField(text, start, end, message.password, message.max.toInt())
                } else {
                    val kind = when {
                        message.password -> 1
                        message.lines -> 2
                        message.number -> 3
                        else -> 0
                    }
                    activity.showUiField(text, start, end, kind, message.hint)
                }
            }
            is ActivityMessage.field_update -> {
                val (text, start, end) = Triple(message.text, message.start.toInt(), message.end.toInt())
                if (message.field == GAME) activity.updateGameField(text, start, end) else activity.updateUiField(text, start, end)
            }
            is ActivityMessage.field_hide -> {
                fields.remove(message.field)
                if (message.field == GAME) activity.hideGameField() else activity.hideUiField()
            }
            else -> {}
        }
    }

    /** Another tab is chosen: the fields shown for this one go, and its text boxes lose the focus. */
    private fun closeFields() {
        for (field in fields.toList()) {
            if (field == GAME) activity.hideGameField() else activity.hideUiField()
            fieldClosed(field)
        }
        fields.clear()
    }

    /** The field above the keyboard was edited: to the slot on screen. */
    fun fieldEdited(field: FieldId, text: String, start: Int, end: Int) {
        send(current, SlotMessage.field_edited(field, text, start.coerceAtLeast(0).toUInt(), end.coerceAtLeast(0).toUInt()))
    }

    /** The field's Send. */
    fun fieldEnter(field: FieldId) {
        send(current, SlotMessage.field_enter(field))
    }

    /** The field went (Back, a touch outside it). */
    fun fieldClosed(field: FieldId) {
        fields.remove(field)
        send(current, SlotMessage.field_closed(field))
    }

    /** The window's insets changed: every slot lays Turu's UI out around them. */
    fun insets(keyboard: Int, cutoutLeft: Int, cutoutRight: Int) {
        insets = Triple(keyboard, cutoutLeft, cutoutRight)
        for (slot in messengers.keys) sendInsets(slot)
    }

    /** The display's refresh rate (Hz), sent to every slot and to each one when it says hello. */
    private var refreshHz = 0f

    fun refreshRate(hz: Float) {
        if (hz == refreshHz) return
        refreshHz = hz
        for (slot in messengers.keys) sendRefreshRate(slot)
    }

    private fun sendRefreshRate(slot: Int) {
        if (refreshHz <= 0f) return
        send(slot, SlotMessage.refresh_rate(Math.round(refreshHz * 1000f).toUInt()))
    }

    private fun sendInsets(slot: Int) {
        val (keyboard, left, right) = insets
        val px = { n: Int -> n.coerceAtLeast(0).toUInt() }
        send(slot, SlotMessage.insets(px(keyboard), px(left), px(right)))
    }

    /**
     * Moves the surface toward [target], without waiting on the main thread: the slot that has it is
     * asked to let go, and its answer ([detached]) carries on. A slot still starting answers once its
     * engine gets to it; meanwhile it keeps the screen, and a newer choice replaces the target.
     */
    private fun clearHanding() {
        handover.clearHanding()
        handingStarted = 0L
    }

    private fun clearHandingFor(slot: Int) {
        if (handover.clearHandingFor(slot)) handingStarted = 0L
    }

    private fun handOver() {
        if (handover.clearStaleHanding(messengers.keys)) handingStarted = 0L
        if (handingToken != 0 || target == 0) return
        val from = attached
        if (from != null && timedOutDetaches.containsValue(from)) return
        if (from != null && from != target && surfaceValid) {
            val messenger = messengers[from]
            if (messenger != null) {
                val token = tokens.incrementAndGet()
                handover.startHanding(token, from)
                handingStarted = SystemClock.elapsedRealtime()
                val message = Message.obtain(null, SlotService.MSG_DETACH, 0, token).apply {
                    replyTo = replyTo(from)
                }
                try {
                    messenger.send(message)
                    return
                } catch (e: Exception) {
                    Log.w(SlotService.TAG, "Shell: couldn't reach slot $from: $e")
                    clearHanding()
                }
            }
            // The previous holder died or couldn't be asked to detach: renew the surface before
            // handing it to another slot so Vulkan doesn't fail with ERROR_NATIVE_WINDOW_IN_USE_KHR.
            attached = null
            renewSurface()
            return
        }
        if (current != target) {
            unbindImportant()
            current = target
            Log.i(SlotService.TAG, "Shell: showing slot $current")
        }
        if (current != 0 && importantBound != current && !recovery.isDisconnected(current) && (messengers.containsKey(current) || current in bound)) {
            bindImportant(current)
        }
        if (activityStarted && handover.canAttach() && !recovery.isDisconnected(current) && attached != current) attach(current)
    }

    /** The answer to the let-go [handOver] asked for, or a late reply to a timed-out sync [detach]. */
    private fun detached(token: Int, answer: Int) {
        val timedOutSlot = timedOutDetaches.remove(token)
        if (timedOutSlot != null) {
            Log.i(SlotService.TAG, "Shell: slot $timedOutSlot let go late (answer=$answer)")
            if (attached == timedOutSlot) {
                attached = null
                if (answer != 1 && messengers[timedOutSlot] != null && surfaceValid) renewSurface()
            }
            clearHandingFor(timedOutSlot)
            handOver()
            return
        }
        val from = handover.completeHanding(token) ?: return
        val waited = SystemClock.elapsedRealtime() - handingStarted
        handingStarted = 0L
        if (answer == 1 || messengers[from] == null) {
            Log.i(SlotService.TAG, "Shell: slot $from let go ($waited ms)")
            if (attached == from) attached = null
            handOver()
        } else {
            Log.w(SlotService.TAG, "Shell: slot $from didn't let go of the surface ($waited ms); staying on it")
            target = from
            run(nativeStillShown(from))
        }
    }

    /**
     * The slot drawing in the surface died without letting it go: the window still counts it as
     * its producer, and a new slot's Vulkan surface on it is refused (`ERROR_NATIVE_WINDOW_IN_USE_KHR`).
     * Hiding and showing the view makes a new surface, which goes to the slot on screen once it's
     * back (`surfaceCreated`, or its hello).
     */
    /** A slot's hello with its control API: its engine is up, and draws as soon as it has the surface. */
    private fun noteReady(slot: Int, engineUp: Boolean) {
        // A slot that's (back) up learns the window's insets and the display's refresh rate.
        sendInsets(slot)
        sendRefreshRate(slot)
        if (engineUp) {
            ready.add(slot)
            recovery.onEngineReady(slot)
            // Given up on and unbound just as it came up after all: bound again, for its surface.
            if (recovery.isOpen(slot) && slot !in bound && bindConnection(slot)) bound.add(slot)
            cancelRecovery(slot)
            updateOverlay()
            if (slot == target && attached != slot) {
                cancelAttachRetry()
                recovery.clearAttachAttempts(slot)
                handOver()
            }
        }
    }

    fun updateOverlay() {
        if (stopped) return
        val now = SystemClock.elapsedRealtime()
        overlay.state = tabOverlayState(
            activityStarted = activityStarted,
            target = target,
            attached = attached,
            ready = ready,
            gaveUp = recovery.hasGivenUp(target, now),
            waitedMs = recovery.waitedForEngine(target, now),
            covered = activity.screens.coversGame(),
        )
        activity.screens.underOverlay(overlay.state != TabOverlayState.HIDDEN)
    }

    /** Bounded fallback in case an OEM keeps the surface alive across INVISIBLE -> VISIBLE without callbacks. */
    private val renewFallback = Runnable {
        if (!stopped && handover.onRenewTimeout()) {
            Log.w(SlotService.TAG, "Shell: surface renewal didn't recreate the surface; clearing latch")
            handOver()
        }
    }

    private val showRenewedSurface = Runnable {
        if (!stopped) {
            view.visibility = View.VISIBLE
            main.postDelayed(renewFallback, RENEW_FALLBACK_MS)
        }
    }

    private val hideForRenew = Runnable {
        if (stopped || !handover.renewingSurface) return@Runnable
        Log.i(SlotService.TAG, "Shell: a new surface for the next slot (the last one's died with it)")
        view.visibility = View.INVISIBLE
        // In a later frame: both in one would change nothing.
        main.postDelayed(showRenewedSurface, 100)
    }

    private fun renewSurface() {
        handover.onRenewStarted()
        main.removeCallbacks(hideForRenew)
        main.removeCallbacks(showRenewedSurface)
        main.removeCallbacks(renewFallback)
        main.post(hideForRenew)
    }

    /** A touch on the activity: to the slot on screen, in window pixels. */
    fun touch(event: MotionEvent) {
        val kind = when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> 0
            MotionEvent.ACTION_MOVE -> 1
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> 2
            MotionEvent.ACTION_CANCEL -> 3
            else -> return
        }
        val indices = if (kind == 1) (0 until event.pointerCount).toList() else listOf(event.actionIndex)
        val data = Bundle().apply {
            putIntArray("kinds", IntArray(indices.size) { kind })
            putIntArray("ids", indices.map { event.getPointerId(it) }.toIntArray())
            putFloatArray("xs", indices.map { event.getX(it) }.toFloatArray())
            putFloatArray("ys", indices.map { event.getY(it) }.toFloatArray())
        }
        send(current, SlotService.MSG_TOUCH, data = data)
    }

    private fun attach(slot: Int, timeoutMs: Long = REQUEST_TIMEOUT_MS) {
        if (messengers[slot] == null) return
        val surface = view.holder.surface
        if (!surface.isValid) {
            scheduleAttachRetry(slot, 0)
            return
        }
        val data = Bundle().apply {
            putParcelable("surface", surface)
            putFloat("density", density)
        }
        val answer = request(slot, SlotService.MSG_ATTACH, data = data, timeoutMs = timeoutMs)
        if (answer == 1) {
            attached = slot
            timedOutDetaches.values.removeAll { it == slot }
            cancelAttachRetry()
            recovery.onAttachSucceeded(slot)
        } else {
            scheduleAttachRetry(slot, answer)
        }
        Log.i(SlotService.TAG, "Shell: surface to slot $slot: ${if (answer == 1) "taken" else "not taken ($answer)"}")
        // The tab coming on screen draws at the cooling level at once, not at the next poll.
        if (answer == 1) pollThermal()
    }

    /**
     * Takes the surface back from the slot that has it, waiting (at most 3 s): only where it must be
     * gone before returning (the activity stopping, the surface destroyed, the slot stopped). True
     * once it let go (or none had it). If the wait times out while the slot's detach is still in
     * flight, the token is recorded so its late reply still clears [attached] and re-triggers
     * [handOver] (avoiding a stuck blank surface and avoiding a second 3 s wait in `surfaceDestroyed`).
     */
    private fun detach(): Boolean {
        val slot = attached ?: return true
        if (timedOutDetaches.containsValue(slot) || (handingToken != 0 && handingSlot == slot)) {
            Log.i(SlotService.TAG, "Shell: slot $slot already detaching; not waiting again")
            return false
        }
        val started = SystemClock.elapsedRealtime()
        val token = tokens.incrementAndGet()
        val answer = request(slot, SlotService.MSG_DETACH, token = token)
        Log.i(SlotService.TAG, "Shell: slot $slot let go: ${answer == 1} (${SystemClock.elapsedRealtime() - started} ms)")
        if (answer == 1 || messengers[slot] == null) {
            attached = null
            clearHandingFor(slot)
        } else if (answer == -2) {
            timedOutDetaches[token] = slot
        }
        return attached == null
    }

    /** Sends and waits for the answer (at most [timeoutMs]); -2 on timeout, -3 when unreachable. */
    private fun request(
        slot: Int,
        what: Int,
        data: Bundle? = null,
        token: Int = tokens.incrementAndGet(),
        timeoutMs: Long = REQUEST_TIMEOUT_MS,
    ): Int {
        val messenger = messengers[slot] ?: return -3
        val latch = CountDownLatch(1)
        val answer = intArrayOf(-2)
        waiting[token] = latch to answer
        val message = Message.obtain(null, what, 0, token).apply {
            this.replyTo = replyTo(slot)
            data?.let { setData(it) }
        }
        try {
            messenger.send(message)
        } catch (e: Exception) {
            waiting.remove(token)
            Log.w(SlotService.TAG, "Shell: couldn't reach slot $slot: $e")
            return -3
        }
        val completed = latch.await(timeoutMs, TimeUnit.MILLISECONDS)
        if (!completed && waiting.remove(token) == null) {
            // `replyTo` already claimed the entry and is about to write `answer[0]` and countDown().
            latch.await()
        }
        return answer[0]
    }

    /** Sends without waiting; the slot learns who the shell is from `replyTo`. */
    private fun send(slot: Int, what: Int, data: Bundle? = null) {
        val message = Message.obtain(null, what).apply {
            replyTo = replyTo(slot)
            data?.let { setData(it) }
        }
        runCatching { messengers[slot]?.send(message) }
    }

    /**
     * The activity became visible or went to the background (`onStart`/`onStop`). Detaching on
     * stop backs up `surfaceDestroyed`: on OEM lock screens or multi-window layouts where Android
     * keeps the `SurfaceView` alive across `onStop`, the slot would otherwise stay at 30 FPS with
     * active GPU rendering and audio while off screen.
     */
    fun foreground(on: Boolean) {
        if (stopped || activityStarted == on) return
        activityStarted = on
        if (on) {
            recoverDisconnected(prioritize = target)
            handOver()
            updateOverlay()
            scheduleReadyCheck()
        } else {
            // Hide the overlay and its indeterminate spinner before detaching off screen so OEMs
            // that keep the window alive across onStop() never animate the spinner in background.
            updateOverlay()
            cancelAllRecoveries()
            cancelAttachRetry()
            main.removeCallbacks(readyCheck)
            detach()
        }
    }

    /** Whether the activity is on screen, for the slots' alerts ([onScreen]). */
    private var onScreen = false

    /** The activity came to the screen or left it: every slot posts its alerts only while it isn't. */
    fun onScreen(on: Boolean) {
        onScreen = on
        for (slot in messengers.keys) sendOnScreen(slot)
        if (on && !stopped) startThermal() else stopThermal()
    }

    /** Stops the thermal listener ([Thermal.listen]) while the poll runs; null when it doesn't. */
    private var unlistenThermal: (() -> Unit)? = null

    /** Polls the phone's thermal readings every [THERMAL_POLL_MS] while the activity is on screen. */
    private val thermalPoll = object : Runnable {
        override fun run() {
            pollThermal()
            main.postDelayed(this, THERMAL_POLL_MS)
        }
    }

    private fun startThermal() {
        if (unlistenThermal != null) return
        unlistenThermal = Thermal.listen(context) { pollThermal() }
        main.post(thermalPoll)
    }

    private fun stopThermal() {
        main.removeCallbacks(thermalPoll)
        unlistenThermal?.invoke()
        unlistenThermal = null
    }

    /**
     * The phone's thermal readings to the Rust side, which works out the cooling level
     * (`turu_frontend::cooling`) and sends it to the slot drawing on screen
     * (docs/THERMAL_PROPOSAL.md, M1). Nothing while no slot draws: nothing would be lighter.
     */
    private fun pollThermal() {
        if (stopped) return
        val slot = attached ?: run {
            // No tab draws and none is about to (the last stopped, or the one to show died): nothing
            // is lighter. Not in a tab switch's gap, which would drop a notice still to be read.
            if (handingToken == 0 && !messengers.containsKey(target)) activity.screens.noCooling()
            return
        }
        val thresholds = Thermal.thresholds()
        run(
            nativeThermal(
                slot,
                Thermal.status(),
                Thermal.headroom(30),
                Thermal.powerSave(),
                thresholds[0],
                thresholds[1],
                thresholds[2],
            ),
        )
    }

    private fun sendOnScreen(slot: Int) {
        send(slot, SlotService.MSG_ON_SCREEN, Bundle().apply { putBoolean("on", onScreen) })
    }

    /** A message to slot [slot] (`ToClient`'s of that name). */
    private fun send(slot: Int, message: SlotMessage) {
        sendJson(slot, SHELL_JSON.encodeToString(SlotMessage.JsonSerializer, message))
    }

    private fun sendJson(slot: Int, json: String) {
        send(slot, SlotService.MSG_TO_CLIENT, Bundle().apply { putString("json", json) })
    }

    private fun intent(slot: Int) = Intent(context, CLASSES[slot - 1])

    @RequiresApi(Build.VERSION_CODES.S)
    private object Api31 {
        @DoNotInline
        fun startForegroundServiceSafe(context: Context, intent: Intent, slot: Int): Boolean = try {
            context.startForegroundService(intent)
            true
        } catch (e: ForegroundServiceStartNotAllowedException) {
            Log.w(SlotService.TAG, "Shell: Android blocked starting slot $slot in background: $e")
            false
        } catch (e: IllegalStateException) {
            Log.w(SlotService.TAG, "Shell: couldn't start slot $slot service: $e")
            false
        } catch (e: SecurityException) {
            Log.w(SlotService.TAG, "Shell: startForegroundService refused for slot $slot: $e")
            false
        }
    }

    companion object {
        /** The slots in the manifest (`Slot1Service` ... `Slot20Service`, `slots::POOL`). */
        const val SLOTS = 20

        /** The most Ruffle tabs among them, as high as Tab Limit goes (`slots::RUFFLE_MOST`). */
        const val RUFFLE_MOST = 9

        /** How often the shell reads the phone's thermal readings while it's on screen. */
        const val THERMAL_POLL_MS = 5000L

        /** How often a stopped process is looked at before the slot starts again ([stillEnding]). */
        private const val ENDING_CHECK_MS = 100L

        /** How long it may take to end by itself. */
        private const val ENDING_KILL_MS = 3_000L

        /** How long a killed one is waited for. */
        private const val ENDING_KILLED_MS = 3_000L

        /** Default synchronous wait for `MSG_ATTACH` / `MSG_DETACH`. */
        private const val REQUEST_TIMEOUT_MS = 3_000L

        /** Shorter synchronous wait for automatic `MSG_ATTACH` retries to stay well below ANR thresholds. */
        private const val ATTACH_RETRY_TIMEOUT_MS = 1_500L

        /** Fallback wait after restoring SurfaceView visibility before clearing a stuck `renewingSurface` latch. */
        private const val RENEW_FALLBACK_MS = 1_000L

        /** The text fields above the keyboard. */
        val GAME = FieldId.GAME
        val UI = FieldId.UI

        /** The shell's messages and actions; one from a newer Rust side may carry more fields. */
        val SHELL_JSON = Json { ignoreUnknownKeys = true }

        /** The slot services, by slot less one (also for Quit Turu, [SlotService]). */
        val CLASSES = listOf(
            Slot1Service::class.java,
            Slot2Service::class.java,
            Slot3Service::class.java,
            Slot4Service::class.java,
            Slot5Service::class.java,
            Slot6Service::class.java,
            Slot7Service::class.java,
            Slot8Service::class.java,
            Slot9Service::class.java,
            Slot10Service::class.java,
            Slot11Service::class.java,
            Slot12Service::class.java,
            Slot13Service::class.java,
            Slot14Service::class.java,
            Slot15Service::class.java,
            Slot16Service::class.java,
            Slot17Service::class.java,
            Slot18Service::class.java,
            Slot19Service::class.java,
            Slot20Service::class.java,
        )

        init {
            System.loadLibrary("turu_android")
        }

        @JvmStatic
        private external fun nativeShellStart(filesDir: String): String

        @JvmStatic
        private external fun nativeFromSlot(slot: Int, json: String): String

        @JvmStatic
        private external fun nativeSlotGone(slot: Int): String

        @JvmStatic
        private external fun nativeStillShown(slot: Int): String

        @JvmStatic
        private external fun nativeAskUsage(): String

        @JvmStatic
        private external fun nativeAskUsageHour(): String

        @JvmStatic
        private external fun nativeThermal(
            slot: Int,
            status: Int,
            headroom: Float,
            powerSave: Boolean,
            light: Float,
            moderate: Float,
            severe: Float,
        ): String
    }
}

/**
 * Pure state machine for [SlotShell]'s surface-renewal and detach-handover latches, kept free of
 * Android framework types so JVM unit tests can exercise every transition.
 */
internal class SlotHandoverLatch {
    var surfaceValid = false
        private set
    var renewingSurface = false
        private set
    var handingToken = 0
        private set
    var handingSlot = 0
        private set

    fun canAttach(): Boolean = surfaceValid && !renewingSurface

    fun onRenewStarted() {
        renewingSurface = true
    }

    fun onSurfaceCreated() {
        surfaceValid = true
        renewingSurface = false
    }

    fun onSurfaceDestroyed() {
        surfaceValid = false
        // Once the old poisoned surface is destroyed, any subsequent surfaceCreated is fresh.
        renewingSurface = false
    }

    /** Clears [renewingSurface] if renewal never triggered `surfaceDestroyed`/`surfaceCreated`. */
    fun onRenewTimeout(): Boolean {
        if (!renewingSurface) return false
        renewingSurface = false
        return true
    }

    fun startHanding(token: Int, slot: Int) {
        handingToken = token
        handingSlot = slot
    }

    /** Clears the handover latch when [token] matches, returning the slot that was handing off. */
    fun completeHanding(token: Int): Int? {
        if (handingToken == 0 || token != handingToken) return null
        val slot = handingSlot
        clearHanding()
        return slot
    }

    fun clearHanding() {
        handingToken = 0
        handingSlot = 0
    }

    fun clearHandingFor(slot: Int): Boolean {
        if (handingToken == 0 || handingSlot != slot) return false
        clearHanding()
        return true
    }

    /** Clears a stuck handover latch if the handing slot is no longer connected. */
    fun clearStaleHanding(connectedSlots: Set<Int>): Boolean {
        if (handingToken == 0 || handingSlot in connectedSlots) return false
        clearHanding()
        return true
    }
}
