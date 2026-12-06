package com.muktiarafi.turu

import android.content.Context
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager

/**
 * How hot the phone is, and whether it saves battery, for the Rust side's readings (`thermal.rs`,
 * docs/THERMAL_PROPOSAL.md, M0). Read on demand from any thread: nothing here listens yet.
 */
object Thermal {
    @Volatile
    private var power: PowerManager? = null

    @Volatile
    private var battery: BatteryManager? = null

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
            power.currentThermalStatus
        } catch (_: RuntimeException) {
            -1
        }
    }

    /**
     * The thermal headroom forecast `seconds` ahead (1.0: the phone reaches `SEVERE`), NaN before
     * Android 11, when the phone doesn't support it, or when asked more than about once a second.
     */
    fun headroom(seconds: Int): Float {
        val power = power ?: return Float.NaN
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return Float.NaN
        }
        return try {
            power.getThermalHeadroom(seconds)
        } catch (_: RuntimeException) {
            Float.NaN
        }
    }

    /** Whether Battery Saver is on. */
    fun powerSave(): Boolean = power?.isPowerSaveMode == true

    /** Whether the phone is charging. */
    fun charging(): Boolean = battery?.isCharging == true
}
