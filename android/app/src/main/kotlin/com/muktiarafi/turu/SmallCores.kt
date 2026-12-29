package com.muktiarafi.turu

import java.io.File

/**
 * Samsung's group for an app that has only a foreground service to show for itself: 10-15 s after it
 * left the screen (sooner the next times), each of its processes with such a service may run on the
 * small cores only. The phone undoes it when a process that counted as a foreground service's becomes
 * something else by itself, such as the screen. Turu's never does: the window is the shell's process
 * and the service a slot's, so without help a slot stays there on screen too
 * ([SlotShell.leaveSmallCores]; docs/ANDROID.md, "Samsung's small cores").
 */
internal object SmallCores {
    /** The group, as `/proc/<pid>/cpuset` has it (One UI 8.5). No other maker's phone is known to have one of that name. */
    private const val GROUP = "/moderate"

    /** Whether [cpuset], the text of a process's `/proc/<pid>/cpuset`, is that group. */
    fun isGroup(cpuset: String?): Boolean = cpuset?.trim() == GROUP

    /** Whether process [pid], one of Turu's, is in it. */
    fun hold(pid: Int): Boolean = isGroup(runCatching { File("/proc/$pid/cpuset").readText() }.getOrNull())
}

/**
 * The slot renewing its foreground service to get off the small cores, and the request it answers:
 * one at a time. An answer to an earlier request, or from a process that's gone, ends nothing.
 */
internal class SmallCoresExit {
    /** The slot, which isn't to be held as important meanwhile (`0` when none). */
    var slot = 0
        private set
    private var token = 0

    fun begin(slot: Int, token: Int) {
        this.slot = slot
        this.token = token
    }

    /** Request [token] was answered or its time is up: whether that ends the renewal under way. */
    fun end(token: Int): Boolean {
        if (slot == 0 || token != this.token) return false
        slot = 0
        return true
    }

    /** [slot]'s process is gone, or told to end. */
    fun forget(slot: Int) {
        if (this.slot == slot) this.slot = 0
    }
}
