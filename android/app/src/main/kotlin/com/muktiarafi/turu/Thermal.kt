package com.muktiarafi.turu

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import androidx.annotation.DoNotInline
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import java.util.concurrent.Executor

/**
 * How hot the phone is, and whether it saves battery (docs/THERMAL_PROPOSAL.md): read for each
 * slot's memory readings (`thermal.rs`, any thread), and by the shell ([SlotShell]), which also
 * listens for changes ([listen]) and works out the cooling level from them.
 */
object Thermal {
    @Volatile
    private var power: PowerManager? = null

    @Volatile
    private var battery: BatteryManager? = null

    /** The last headroom read and when (elapsed ms): asked again within [HEADROOM_REUSE_MS], it's kept. */
    @Volatile
    private var lastHeadroom = Float.NaN

    @Volatile
    private var lastHeadroomAt = 0L

    private const val HEADROOM_REUSE_MS = 2000L

    /** The phone's thresholds, once it gave them ([thresholds]). */
    @Volatile
    private var knownThresholds: FloatArray? = null

    /** Once per process, before the engine starts. */
    fun start(context: Context) {
        power = context.getSystemService(PowerManager::class.java)
        battery = context.getSystemService(BatteryManager::class.java)
    }

    /**
     * Android's thermal status (`PowerManager.THERMAL_STATUS_*`: 0 none to 6 shutdown), or -1
     * before Android 10 or without the service.
     */
    fun status(): Int {
        val power = power ?: return -1
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return -1
        }
        // A failing system service throws; the Rust side's call must not see it.
        return try {
            Api29.status(power)
        } catch (_: RuntimeException) {
            -1
        }
    }

    /**
     * The thermal headroom forecast `seconds` ahead (1.0: the phone reaches `SEVERE`), NaN before
     * Android 11, when the phone doesn't support it, or when asked more than about once a second.
     */
    @Synchronized
    fun headroom(seconds: Int): Float {
        val power = power ?: return Float.NaN
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return Float.NaN
        }
        // Asked again soon after (a tab coming on screen just after a poll), the last answer:
        // Android answers NaN to calls much closer than a second apart.
        val now = SystemClock.elapsedRealtime()
        if (lastHeadroomAt != 0L && now - lastHeadroomAt < HEADROOM_REUSE_MS) {
            return lastHeadroom
        }
        lastHeadroom = try {
            Api30.headroom(power, seconds)
        } catch (_: RuntimeException) {
            Float.NaN
        }
        lastHeadroomAt = now
        return lastHeadroom
    }

    /**
     * The phone's own headroom at `LIGHT`, `MODERATE` and `SEVERE` (Android 15+), NaN where it has
     * none: the cooling thresholds when the phone gives them. Read until the phone answers, then kept.
     */
    fun thresholds(): FloatArray {
        knownThresholds?.let { return it }
        val none = floatArrayOf(Float.NaN, Float.NaN, Float.NaN)
        val power = power ?: return none
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return none
        }
        val thresholds = Api35.thresholds(power) ?: return none
        if (!thresholds[1].isNaN() && !thresholds[2].isNaN()) knownThresholds = thresholds
        return thresholds
    }

    /**
     * Calls [changed] on the main thread when the thermal status (Android 10+) or Battery Saver
     * changes; the returned function stops it.
     */
    fun listen(context: Context, changed: () -> Unit): () -> Unit {
        val power = power ?: return {}
        val main = ContextCompat.getMainExecutor(context)
        val stopThermal = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            Api29.listen(power, main, changed)
        } else {
            null
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = changed()
        }
        ContextCompat.registerReceiver(
            context,
            receiver,
            IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        return {
            stopThermal?.invoke()
            runCatching { context.unregisterReceiver(receiver) }
        }
    }

    /** Whether Battery Saver is on. */
    fun powerSave(): Boolean = power?.isPowerSaveMode == true

    /** Whether the phone is charging. */
    fun charging(): Boolean = battery?.isCharging == true

    @RequiresApi(Build.VERSION_CODES.Q)
    private object Api29 {
        @DoNotInline
        fun status(power: PowerManager): Int = power.currentThermalStatus

        @DoNotInline
        fun listen(power: PowerManager, main: Executor, changed: () -> Unit): () -> Unit {
            val listener = PowerManager.OnThermalStatusChangedListener { changed() }
            try {
                power.addThermalStatusListener(main, listener)
            } catch (_: RuntimeException) {
                // No thermal service: the poll still reads what there is.
                return {}
            }
            return {
                runCatching { power.removeThermalStatusListener(listener) }
            }
        }
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private object Api30 {
        @DoNotInline
        fun headroom(power: PowerManager, seconds: Int): Float = power.getThermalHeadroom(seconds)
    }

    @RequiresApi(Build.VERSION_CODES.VANILLA_ICE_CREAM)
    private object Api35 {
        @DoNotInline
        fun thresholds(power: PowerManager): FloatArray? {
            val map = try {
                power.thermalHeadroomThresholds
            } catch (_: RuntimeException) {
                return null
            }
            return floatArrayOf(
                map[PowerManager.THERMAL_STATUS_LIGHT] ?: Float.NaN,
                map[PowerManager.THERMAL_STATUS_MODERATE] ?: Float.NaN,
                map[PowerManager.THERMAL_STATUS_SEVERE] ?: Float.NaN,
            )
        }
    }
}
