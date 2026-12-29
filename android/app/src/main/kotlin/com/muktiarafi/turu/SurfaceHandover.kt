package com.muktiarafi.turu

/**
 * Who may draw in the window's surface: [SlotShell]'s side of moving it between the slots, free of
 * Android's types so JVM unit tests can go through every order things happen in.
 *
 * One slot at a time, the [holder]: from the moment it's asked to draw ([Step.Attach]) until it
 * said it let go. Every request has a token, and only the answer to the last one counts. A slot
 * that doesn't answer in time, or is gone, leaves it unknown whether it still has the surface: that
 * surface is never given to another slot, the window makes a new one ([Step.Renew]).
 */
internal class SurfaceHandover {
    sealed interface Step {
        /** Ask [slot] to draw in the surface; the answer goes to [onAttachAnswer]. */
        data class Attach(val slot: Int, val token: Int) : Step

        /** Ask [slot] to let it go; the answer goes to [onDetachAnswer]. */
        data class Detach(val slot: Int, val token: Int) : Step

        /** Have the window make a new surface. */
        data object Renew : Step
    }

    enum class Phase { ATTACHING, ATTACHED, DETACHING }

    /** A request nobody answered in time ([onDeadline]). */
    data class Unanswered(val slot: Int, val phase: Phase)

    var surfaceValid = false
        private set

    /** A new surface is on its way. */
    var renewing = false
        private set

    /** A slot may still draw in this surface, or couldn't at all: not for another try. */
    var suspect = false
        private set

    /** The slot that has the surface, or may ([phase] says which); 0 for none. */
    var holder = 0
        private set
    var phase = Phase.ATTACHED
        private set

    /** The last request's token. */
    var token = 0
        private set

    /** The last request takes long enough for the user to wonder. */
    private var slow = false

    /** No slot's picture is there to look at meanwhile: the last one asked couldn't draw, or was lost. */
    private var blank = true

    /** The slot that draws, as far as anyone looking can tell (a switch is over in a moment); null for none. */
    val drawing: Int?
        get() = holder.takeIf { it != 0 && (phase == Phase.ATTACHED || !(slow || blank)) }

    /** The slot drawing for sure: resizes and touches go to it. */
    val attached: Int?
        get() = holder.takeIf { it != 0 && phase == Phase.ATTACHED }

    /**
     * What to do next to have [target] draw (0: no slot), or null while there's nothing to do or an
     * answer to wait for. [reachable]: the slots connected; [mayAttach]: the activity is on screen and
     * [target] isn't past its attempts.
     */
    fun next(target: Int, reachable: Set<Int>, mayAttach: Boolean, newToken: () -> Int): Step? {
        if (holder != 0) {
            if (holder !in reachable) {
                lost()
            } else if (phase == Phase.DETACHING || holder == target) {
                return null
            } else {
                return takeBack(newToken)
            }
        }
        if (target == 0 || !mayAttach || !surfaceValid || renewing) return null
        if (suspect) {
            renewing = true
            return Step.Renew
        }
        if (target !in reachable) return null
        ask(target, Phase.ATTACHING, newToken())
        return Step.Attach(target, token)
    }

    /** Asks the holder to let go at once, whatever [next] would do; null when it's asked already or there's none. */
    fun takeBack(newToken: () -> Int): Step.Detach? {
        if (holder == 0 || phase == Phase.DETACHING) return null
        ask(holder, Phase.DETACHING, newToken())
        return Step.Detach(holder, token)
    }

    private fun ask(slot: Int, phase: Phase, token: Int) {
        holder = slot
        this.phase = phase
        this.token = token
        slow = false
    }

    /** Whether the answer was to the last request; [drawn]: the slot draws in the surface now, else it doesn't have it. */
    fun onAttachAnswer(token: Int, drawn: Boolean): Boolean {
        if (holder == 0 || phase != Phase.ATTACHING || token != this.token) return false
        if (drawn) phase = Phase.ATTACHED else holder = 0
        blank = !drawn
        return true
    }

    /** Whether the answer was to the last request; [letGo]: the slot has nothing of the surface any more. */
    fun onDetachAnswer(token: Int, letGo: Boolean): Boolean {
        if (holder == 0 || phase != Phase.DETACHING || token != this.token) return false
        if (letGo) holder = 0 else lost()
        return true
    }

    /** The time for request [token] is up: what wasn't answered, or null when it was. */
    fun onDeadline(token: Int): Unanswered? {
        if (holder == 0 || phase == Phase.ATTACHED || token != this.token) return null
        return Unanswered(holder, phase).also { lost() }
    }

    /** Request [token] takes a while: whether it's still not answered. */
    fun onSlow(token: Int): Boolean {
        if (holder == 0 || phase == Phase.ATTACHED || token != this.token) return false
        slow = true
        return true
    }

    /** [slot]'s process or connection is gone. Its buffers may still be on the surface: it wants a new one. */
    fun onSlotGone(slot: Int) {
        if (holder == slot) lost()
    }

    /** The last slot asked couldn't draw in this surface: the next try, whoever's, gets a new one. */
    fun giveUpSurface() {
        if (holder == 0) suspect = surfaceValid
    }

    private fun lost() {
        holder = 0
        suspect = surfaceValid
        blank = true
    }

    fun onSurfaceCreated() {
        surfaceValid = true
        renewing = false
        suspect = false
    }

    /** After [takeBack] and its answer, or the end of the wait for it. */
    fun onSurfaceDestroyed() {
        if (holder != 0) lost()
        surfaceValid = false
        renewing = false
        suspect = false
    }

    /**
     * The new surface never came (a phone that keeps it while the view is hidden): whether it was
     * still waited for. The old one goes on, better than none: Android lets one process at a time
     * draw in it, so the next slot is refused, and tries again, while the last still has it.
     */
    fun onRenewTimeout(): Boolean {
        if (!renewing) return false
        renewing = false
        suspect = false
        return true
    }
}
