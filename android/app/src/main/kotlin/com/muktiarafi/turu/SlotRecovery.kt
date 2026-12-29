package com.muktiarafi.turu

/**
 * Pure state machine for [SlotShell]'s disconnected-slot recovery and surface-attach retries:
 * - Tracks which slots are open, which are waiting on their initial bind (`neverConnected`), and
 *   which are disconnected (process death via `onServiceDisconnected` or permanent binding death
 *   via `onBindingDied` / `onNullBinding`).
 * - Computes bounded backoff delays and connect-watchdog timers while the activity is in the
 *   foreground, defers recovery while backgrounded, and plans recovery/watchdogs on foreground
 *   return and tab selection (with debounce so repeated taps don't churn an in-flight bind).
 * - Tracks how long a bound slot's engine has taken to say it's up ([waitedForEngine]). Connected
 *   isn't started: the engine may be stuck, or its hello lost. It's asked again ([unready]), never
 *   restarted by itself: a slow start is normal (a scripts update waits up to 120 s for another
 *   tab's, and then downloads).
 * - Tracks bounded retries when `MSG_ATTACH` fails or times out (using longer backoff after
 *   timeouts to avoid main-thread ANRs).
 *
 * Kept free of Android framework types so JVM unit tests can exercise every transition.
 */
internal class SlotRecovery(
    private val disconnectDelaysMs: LongArray = DISCONNECT_DELAYS_MS,
    private val bindingDiedDelaysMs: LongArray = BINDING_DIED_DELAYS_MS,
    private val attachDelaysMs: LongArray = ATTACH_DELAYS_MS,
    private val attachTimeoutDelaysMs: LongArray = ATTACH_TIMEOUT_DELAYS_MS,
    private val connectWatchdogMs: Long = CONNECT_WATCHDOG_MS,
    private val tabNudgeDebounceMs: Long = TAB_NUDGE_DEBOUNCE_MS,
) {
    enum class DisconnectKind {
        PROCESS_DIED,
        BINDING_DIED,
    }

    /** What [SlotShell] should do when returning to the foreground (`onStart`). */
    data class ForegroundPlan(
        /** Open disconnected (or stalled never-connected) slots to recover immediately. */
        val recoverNow: List<Int>,
        /** Freshly started never-connected slots that need a connect watchdog (slot -> delay ms). */
        val watchdogs: Map<Int, Long>,
    )

    private val openSlots = linkedSetOf<Int>()
    private val neverConnected = linkedMapOf<Int, Long>()
    /** Bound slots whose engine has not reported `ready` yet, since when; a crash here burns a recovery attempt even if the OS restarted the service before the timer fired. */
    private val awaitingEngineReady = linkedMapOf<Int, Long>()
    /** Slots with a recovery attempt under way ([lastAttemptAtMs]): not connected, nor known to have failed. */
    private val attempting = mutableSetOf<Int>()
    private val disconnectedSlots = linkedMapOf<Int, DisconnectKind>()
    private val recoveryAttempts = mutableMapOf<Int, Int>()
    private val lastAttemptAtMs = mutableMapOf<Int, Long>()
    private val attachAttempts = mutableMapOf<Int, Int>()

    fun isOpen(slot: Int): Boolean = slot in openSlots

    fun isDisconnected(slot: Int): Boolean = slot in disconnectedSlots

    /** True when [slot] is disconnected and has exhausted its automatic recovery attempts (even while backgrounded). */
    fun isExhausted(slot: Int): Boolean {
        val kind = disconnectedSlots[slot] ?: return false
        val limit = if (kind == DisconnectKind.BINDING_DIED) bindingDiedDelaysMs.size else disconnectDelaysMs.size
        return (recoveryAttempts[slot] ?: 0) >= limit
    }

    /**
     * Whether [slot] is down and nothing more is done about it by itself: past its attempts, the last
     * of which had [connectWatchdogMs] to connect. Only a tap or [onRetry] goes on from here.
     */
    fun hasGivenUp(slot: Int, nowMs: Long): Boolean {
        if (!isExhausted(slot)) return false
        val last = lastAttemptAtMs[slot]
        return slot !in attempting || last == null || nowMs - last >= connectWatchdogMs
    }

    /** The bound slots whose engine hasn't said it's up: to be asked again every [READY_CHECK_MS]. */
    fun unready(): List<Int> = awaitingEngineReady.keys.toList()

    /** How long bound [slot]'s engine has been starting up (in ms); null when it's up, or not bound. */
    fun waitedForEngine(slot: Int, nowMs: Long): Long? =
        awaitingEngineReady[slot]?.let { (nowMs - it).coerceAtLeast(0L) }

    /**
     * Try again: whatever is left of [slot]'s last start is stopped, and it starts anew with all its
     * attempts. Returns the delay in ms before the first, which leaves its process time to end; null
     * when [slot] is closed or the activity is in the background.
     */
    fun onRetry(slot: Int, foreground: Boolean): Long? {
        if (!foreground || slot !in openSlots) return null
        neverConnected.remove(slot)
        awaitingEngineReady.remove(slot)
        attempting.remove(slot)
        recoveryAttempts.remove(slot)
        lastAttemptAtMs.remove(slot)
        attachAttempts.remove(slot)
        disconnectedSlots[slot] = DisconnectKind.BINDING_DIED
        return bindingDiedDelaysMs.firstOrNull()
    }

    /** Records a slot opened by the shell (`startSlot`). */
    fun onStartSlot(slot: Int, nowMs: Long) {
        openSlots.add(slot)
        neverConnected[slot] = nowMs
        awaitingEngineReady.remove(slot)
        attempting.remove(slot)
        disconnectedSlots.remove(slot)
        recoveryAttempts.remove(slot)
        lastAttemptAtMs.remove(slot)
        attachAttempts.remove(slot)
    }

    /** Records that the initial `startForegroundService` or `bindService` failed for an open slot. */
    fun onInitialBindFailed(slot: Int, foreground: Boolean): Long? {
        if (slot !in openSlots) return null
        neverConnected.remove(slot)
        awaitingEngineReady.remove(slot)
        return onDisconnected(slot, bindingDead = true, foreground = foreground)
    }

    /**
     * Watchdog delay for a freshly started slot (`startSlot` succeeded while foregrounded) so an
     * initial bind that dies before `onBind` or stalls still transitions into recovery.
     */
    fun initialWatchdogDelay(slot: Int, foreground: Boolean, nowMs: Long): Long? {
        if (!foreground || slot !in openSlots) return null
        val startedAt = neverConnected[slot] ?: return null
        val elapsed = (nowMs - startedAt).coerceAtLeast(0L)
        return (connectWatchdogMs - elapsed).coerceAtLeast(0L)
    }

    /** Records `onServiceConnected`: the slot's binder is live again. Keeps [recoveryAttempts] until [onEngineReady]. */
    fun onConnected(slot: Int, nowMs: Long) {
        neverConnected.remove(slot)
        disconnectedSlots.remove(slot)
        attempting.remove(slot)
        awaitingEngineReady[slot] = nowMs
    }

    /**
     * Records that a slot's engine actually came up (`ToShell::Hello` with control API), resetting
     * its automatic retry budget so repeated connect-then-exit-88 init failures remain bounded.
     */
    fun onEngineReady(slot: Int) {
        neverConnected.remove(slot)
        awaitingEngineReady.remove(slot)
        attempting.remove(slot)
        disconnectedSlots.remove(slot)
        recoveryAttempts.remove(slot)
        lastAttemptAtMs.remove(slot)
    }

    /**
     * Records that a slot bound while still in pre-start (no engine yet, awaiting foreground
     * `startForegroundService` promotion). Schedules recovery with the faster `BINDING_DIED`
     * backoff while foregrounded without resetting [recoveryAttempts], or defers until foreground.
     */
    fun onPreStartBound(slot: Int, foreground: Boolean): Long? {
        awaitingEngineReady.remove(slot)
        return onDisconnected(slot, bindingDead = true, foreground = foreground)
    }

    /**
     * Records `onServiceDisconnected` (`bindingDead = false`) or `onBindingDied`/`onNullBinding`
     * (`bindingDead = true`). Returns the delay in ms before attempting recovery, or `null` when
     * the slot is closed, the activity is in the background, or automatic retries are exhausted.
     *
     * Does not increment the attempt count for follow-up `onBindingDied` upgrades on an already
     * disconnected slot. If the slot had connected via `BIND_AUTO_CREATE` restart and died before
     * reaching [onEngineReady], counts that crash immediately so OS restarts cannot bypass the cap.
     */
    fun onDisconnected(slot: Int, bindingDead: Boolean, foreground: Boolean): Long? {
        attachAttempts.remove(slot)
        if (slot !in openSlots) return null
        neverConnected.remove(slot)
        val prevKind = disconnectedSlots[slot]
        attempting.remove(slot)
        val preReadyCrash = awaitingEngineReady.remove(slot) != null
        if (preReadyCrash && prevKind == null) {
            recoveryAttempts[slot] = (recoveryAttempts[slot] ?: 0) + 1
        }
        val kind = if (bindingDead || prevKind == DisconnectKind.BINDING_DIED) {
            DisconnectKind.BINDING_DIED
        } else {
            DisconnectKind.PROCESS_DIED
        }
        disconnectedSlots[slot] = kind
        if (!foreground) return null
        val schedule = if (kind == DisconnectKind.BINDING_DIED) bindingDiedDelaysMs else disconnectDelaysMs
        val attempt = recoveryAttempts[slot] ?: 0
        return schedule.getOrNull(attempt)
    }

    /**
     * Consumes one automatic recovery attempt for [slot] right before calling `startForegroundService`
     * and rebinding. Also promotes a stalled [neverConnected] slot into `PROCESS_DIED`. Returns
     * `false` if [slot] is no longer open, already connected, or past its cap.
     */
    fun takeRecoveryAttempt(slot: Int, nowMs: Long): Boolean {
        if (slot !in openSlots) return false
        if (neverConnected.remove(slot) != null && slot !in disconnectedSlots) {
            disconnectedSlots[slot] = DisconnectKind.PROCESS_DIED
        }
        val kind = disconnectedSlots[slot] ?: return false
        val limit = if (kind == DisconnectKind.BINDING_DIED) bindingDiedDelaysMs.size else disconnectDelaysMs.size
        val attempt = recoveryAttempts[slot] ?: 0
        if (attempt >= limit) return false
        recoveryAttempts[slot] = attempt + 1
        lastAttemptAtMs[slot] = nowMs
        attempting.add(slot)
        return true
    }

    /**
     * Connect-watchdog delay after a recovery attempt's `startForegroundService` + `bindService`
     * succeeded asynchronously. If `onServiceConnected` never arrives (e.g. crash before `onBind`
     * or OEM stall), firing this timer triggers the next bounded attempt. Returns `null` when
     * backgrounded, closed, connected, or retries are exhausted.
     */
    fun watchdogDelayAfterAttempt(slot: Int, foreground: Boolean): Long? {
        if (!foreground || slot !in openSlots) return null
        val kind = disconnectedSlots[slot] ?: return null
        val schedule = if (kind == DisconnectKind.BINDING_DIED) bindingDiedDelaysMs else disconnectDelaysMs
        val attempt = recoveryAttempts[slot] ?: 0
        val nextDelay = schedule.getOrNull(attempt) ?: return null
        return maxOf(connectWatchdogMs, nextDelay)
    }

    /**
     * Activity returned to the foreground (`onStart`): resets retry budgets, returns disconnected
     * (or stalled never-connected) slots to recover immediately with [prioritize] first, and arms
     * connect watchdogs for freshly started slots without disturbing their in-flight initial bind.
     * An engine still starting is timed from now: Android may have stopped its process meanwhile.
     */
    fun onForeground(prioritize: Int = 0, nowMs: Long): ForegroundPlan {
        recoveryAttempts.clear()
        lastAttemptAtMs.clear()
        attachAttempts.clear()
        attempting.clear()
        for (slot in unready()) awaitingEngineReady[slot] = nowMs
        val watchdogs = linkedMapOf<Int, Long>()
        for (slot in openSlots) {
            val startedAt = neverConnected[slot] ?: continue
            val elapsed = (nowMs - startedAt).coerceAtLeast(0L)
            if (elapsed >= connectWatchdogMs) {
                neverConnected.remove(slot)
                disconnectedSlots.putIfAbsent(slot, DisconnectKind.PROCESS_DIED)
            } else {
                watchdogs[slot] = connectWatchdogMs - elapsed
            }
        }
        val pending = openSlots.filter { it in disconnectedSlots }
        val ordered = if (prioritize != 0 && prioritize in pending) {
            listOf(prioritize) + pending.filter { it != prioritize }
        } else {
            pending
        }
        return ForegroundPlan(recoverNow = ordered, watchdogs = watchdogs)
    }

    /**
     * User tapped or switched to [slot]: resets its attach retry budget and, if disconnected (or
     * never-connected past [tabNudgeDebounceMs]) while in the foreground and not already mid-attempt
     * within [tabNudgeDebounceMs], resets its recovery budget and returns `true` to recover now.
     */
    fun onTabSelected(slot: Int, foreground: Boolean, nowMs: Long): Boolean {
        attachAttempts.remove(slot)
        if (!foreground || slot !in openSlots) return false
        val startedAt = neverConnected[slot]
        if (startedAt != null) {
            if ((nowMs - startedAt).coerceAtLeast(0L) < tabNudgeDebounceMs) return false
            neverConnected.remove(slot)
            disconnectedSlots[slot] = DisconnectKind.PROCESS_DIED
            recoveryAttempts.remove(slot)
            lastAttemptAtMs.remove(slot)
            return true
        }
        if (slot !in disconnectedSlots) return false
        val last = lastAttemptAtMs[slot]
        if (last != null && (nowMs - last).coerceAtLeast(0L) < tabNudgeDebounceMs) return false
        recoveryAttempts.remove(slot)
        lastAttemptAtMs.remove(slot)
        return true
    }

    /**
     * Records a failed or timed-out `MSG_ATTACH` for [slot] and returns the next retry delay in ms,
     * or `null` when backgrounded, closed, disconnected, or past the retry cap.
     * Uses [attachTimeoutDelaysMs] after a synchronous timeout so retries leave plenty of responsive
     * main-thread time between waits.
     */
    fun onAttachFailed(slot: Int, timedOut: Boolean, foreground: Boolean): Long? {
        if (!foreground || slot !in openSlots || slot in disconnectedSlots || slot in neverConnected) return null
        val schedule = if (timedOut) attachTimeoutDelaysMs else attachDelaysMs
        val attempt = attachAttempts[slot] ?: 0
        val delay = schedule.getOrNull(attempt) ?: return null
        attachAttempts[slot] = attempt + 1
        return delay
    }

    fun onAttachSucceeded(slot: Int) {
        attachAttempts.remove(slot)
    }

    fun clearAttachAttempts(slot: Int) {
        attachAttempts.remove(slot)
    }

    /** Records a closed tab (`stopSlot`). */
    fun onStopSlot(slot: Int) {
        openSlots.remove(slot)
        neverConnected.remove(slot)
        awaitingEngineReady.remove(slot)
        attempting.remove(slot)
        disconnectedSlots.remove(slot)
        recoveryAttempts.remove(slot)
        lastAttemptAtMs.remove(slot)
        attachAttempts.remove(slot)
    }

    /** Activity destroyed (`stop`). */
    fun onStopAll() {
        openSlots.clear()
        neverConnected.clear()
        awaitingEngineReady.clear()
        attempting.clear()
        disconnectedSlots.clear()
        recoveryAttempts.clear()
        lastAttemptAtMs.clear()
        attachAttempts.clear()
    }

    companion object {
        /** Grace period after `onServiceDisconnected` so normal `START_STICKY` restarts finish first. */
        val DISCONNECT_DELAYS_MS = longArrayOf(2_000L, 4_000L, 8_000L)

        /** Faster recovery after `onBindingDied` / `onNullBinding`, which Android will never reconnect on its own. */
        val BINDING_DIED_DELAYS_MS = longArrayOf(500L, 2_000L, 5_000L)

        /** Minimum wait before retrying an in-flight async `startForegroundService` + `bindService`. */
        const val CONNECT_WATCHDOG_MS = 6_000L

        /** How often a bound slot whose engine hasn't said it's up is asked again. */
        const val READY_CHECK_MS = 15_000L

        /**
         * How long an engine starts up before the overlay says it's slow and offers Try again: past
         * the 120 s a scripts update waits for another tab's (`turu.rs`), with time to download.
         */
        const val SLOW_START_MS = 300_000L

        /** Suppresses redundant rebinds from rapid taps while a start or recovery attempt is in flight. */
        const val TAB_NUDGE_DEBOUNCE_MS = 2_000L

        /** Bounded retries after a fast non-timeout `MSG_ATTACH` failure (`0` invalid surface, `-3` send error). */
        val ATTACH_DELAYS_MS = longArrayOf(500L, 1_500L, 3_000L)

        /** Slower, shorter-capped retries after a `MSG_ATTACH` timeout (`-2`) to avoid main-thread ANRs. */
        val ATTACH_TIMEOUT_DELAYS_MS = longArrayOf(2_000L, 4_000L)
    }
}
