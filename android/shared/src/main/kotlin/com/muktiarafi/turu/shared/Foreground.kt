package com.muktiarafi.turu.shared

import android.app.Activity
import android.app.Application
import android.content.Context
import android.os.Bundle
import android.os.Handler
import android.os.Looper

/**
 * Which of the app's activities is on screen, if one is: [Alerts] posts only while none is (the
 * beep and Turu's windows say it on screen), and [PackageUpdate] shows Android's install
 * confirmation from it.
 */
object Foreground {
    /** The app's activity on screen, or null. */
    @Volatile
    var activity: Activity? = null
        private set

    private val resumedListeners = mutableListOf<(Activity) -> Unit>()
    private val screenListeners = mutableListOf<(Boolean) -> Unit>()

    private var watching = false

    /**
     * Follows the app's activities from now on, once. `current` is an activity already on screen
     * (resumed before this could hear it): Turu Mas's, whose activity is AIR's. Turu calls this
     * from its activity's `onCreate`, before it resumes.
     */
    fun watch(context: Context, current: Activity? = null) {
        val hasListeners = synchronized(this) {
            if (watching) return
            watching = true
            activity = current
            current != null && screenListeners.isNotEmpty()
        }
        (context.applicationContext as Application).registerActivityLifecycleCallbacks(
            object : Application.ActivityLifecycleCallbacks {
                override fun onActivityResumed(a: Activity) {
                    val wasOnScreen = activity != null
                    activity = a
                    synchronized(this@Foreground) { resumedListeners.toList() }.forEach { it(a) }
                    if (!wasOnScreen) {
                        synchronized(this@Foreground) { screenListeners.toList() }.forEach { it(true) }
                    }
                }

                override fun onActivityPaused(a: Activity) {
                    if (activity === a) {
                        activity = null
                        synchronized(this@Foreground) { screenListeners.toList() }.forEach { it(false) }
                    }
                }

                override fun onActivityCreated(a: Activity, savedInstanceState: Bundle?) {}
                override fun onActivityStarted(a: Activity) {}
                override fun onActivityStopped(a: Activity) {}
                override fun onActivitySaveInstanceState(a: Activity, outState: Bundle) {}
                override fun onActivityDestroyed(a: Activity) {}
            },
        )
        if (hasListeners) {
            val notify = {
                if (activity != null) {
                    synchronized(this) { screenListeners.toList() }.forEach { it(true) }
                }
            }
            if (Looper.myLooper() == Looper.getMainLooper()) {
                notify()
            } else {
                Handler(Looper.getMainLooper()).post(notify)
            }
        }
    }

    /** Calls `listener` each time one of the app's activities comes to the screen (main thread). */
    @Synchronized
    fun onResumed(listener: (Activity) -> Unit) {
        resumedListeners.add(listener)
    }

    /**
     * Calls `listener` on the main thread when the app comes to the screen (`true`) or leaves it
     * (`false`); the returned function stops listening.
     */
    @Synchronized
    fun listen(listener: (Boolean) -> Unit): () -> Unit {
        screenListeners.add(listener)
        return {
            synchronized(this) {
                screenListeners.remove(listener)
            }
        }
    }
}
