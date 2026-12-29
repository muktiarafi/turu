package com.muktiarafi.turu

import com.muktiarafi.turu.SurfaceHandover.Phase
import com.muktiarafi.turu.SurfaceHandover.Step
import com.muktiarafi.turu.SurfaceHandover.Unanswered
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Every order a tab switch, Home and a slow or dead slot can come in ([SurfaceHandover]). */
class SurfaceHandoverTest {
    private val handover = SurfaceHandover()
    private var tokens = 0
    private val connected = mutableSetOf(A, B, C)
    private var target = 0

    /** What the shell does next with `slot` chosen. */
    private fun show(slot: Int): Step? {
        target = slot
        return next()
    }

    private fun next(mayAttach: Boolean = true) = handover.next(target, connected, mayAttach) { ++tokens }

    /** `slot` chosen, asked and drawing. */
    private fun drawing(slot: Int) {
        handover.onSurfaceCreated()
        val attach = show(slot) as Step.Attach
        assertTrue(handover.onAttachAnswer(attach.token, drawn = true))
        assertEquals(slot, handover.attached)
    }

    @Test
    fun aSwitchAsksTheOldSlotFirst() {
        assertNull("no surface yet", show(A))
        drawing(A)
        assertNull("nothing left to do", next())
        val detach = show(B) as Step.Detach
        assertEquals(A, detach.slot)
        assertNull("asked once", next())
        assertTrue(handover.onDetachAnswer(detach.token, letGo = true))
        val attach = next() as Step.Attach
        assertEquals(B, attach.slot)
        assertNull("B may draw from now on", handover.attached)
        assertTrue(handover.onAttachAnswer(attach.token, drawn = true))
        assertEquals(B, handover.attached)
        assertFalse(handover.suspect)
    }

    @Test
    fun theLastChoiceWins() {
        drawing(A)
        // A, B, then C before A let go: C gets it from A.
        val detach = show(B) as Step.Detach
        assertNull(show(C))
        handover.onDetachAnswer(detach.token, letGo = true)
        val attach = next() as Step.Attach
        assertEquals(C, attach.slot)
        // Back to A while C is still getting it: C lets go first, and its answer comes too late.
        val again = show(A) as Step.Detach
        assertEquals(C, again.slot)
        assertFalse(handover.onAttachAnswer(attach.token, drawn = true))
        handover.onDetachAnswer(again.token, letGo = true)
        assertEquals(A, (next() as Step.Attach).slot)
    }

    @Test
    fun theSameTabAgainWhileItLetsGoGetsTheSurfaceBack() {
        drawing(A)
        val detach = show(B) as Step.Detach
        assertNull(show(A))
        handover.onDetachAnswer(detach.token, letGo = true)
        val attach = next() as Step.Attach
        assertEquals("asked again: A stopped drawing", A, attach.slot)
    }

    @Test
    fun aSlotThatDoesntAnswerKeepsTheOldSurface() {
        drawing(A)
        val detach = show(B) as Step.Detach
        assertEquals(Unanswered(A, Phase.DETACHING), handover.onDeadline(detach.token))
        assertEquals("never the same one", Step.Renew, next())
        assertNull(next())
        handover.onSurfaceDestroyed()
        assertNull(next())
        handover.onSurfaceCreated()
        val attach = next() as Step.Attach
        assertEquals(B, attach.slot)
        // A's answer comes after all: about a surface nobody has any more.
        assertFalse(handover.onDetachAnswer(detach.token, letGo = true))
        assertTrue(handover.onAttachAnswer(attach.token, drawn = true))
        assertEquals(B, handover.attached)
        // A late answer after A got the new one is as harmless.
        val back = show(A) as Step.Detach
        handover.onDetachAnswer(back.token, letGo = true)
        val toA = next() as Step.Attach
        assertFalse(handover.onDetachAnswer(detach.token, letGo = false))
        assertTrue(handover.onAttachAnswer(toA.token, drawn = true))
        assertEquals(A, handover.attached)
        assertNull(next())
    }

    @Test
    fun aSlotThatCouldntLetGoKeepsTheOldSurfaceToo() {
        drawing(A)
        val detach = show(B) as Step.Detach
        assertTrue(handover.onDetachAnswer(detach.token, letGo = false))
        assertEquals(Step.Renew, next())
    }

    @Test
    fun homeDuringASwitchWaitsForTheAnswerOnItsWay() {
        drawing(A)
        val detach = show(B) as Step.Detach
        assertNull("not asked twice", handover.takeBack { ++tokens })
        assertEquals(detach.token, handover.token)
        // It answers in time.
        handover.onDetachAnswer(detach.token, letGo = true)
        assertNull(next(mayAttach = false))
        handover.onSurfaceDestroyed()
        // Back on screen: the tab chosen last, on the new surface.
        assertNull(next())
        handover.onSurfaceCreated()
        assertEquals(B, (next() as Step.Attach).slot)
    }

    @Test
    fun homeThatTimesOutNeverHandsTheSurfaceOver() {
        drawing(A)
        val detach = handover.takeBack { ++tokens }!!
        assertEquals(A, detach.slot)
        assertEquals(Unanswered(A, Phase.DETACHING), handover.onDeadline(detach.token))
        // Only onStop, the surface stays (a lock screen that keeps it): back on screen, a new one.
        assertNull(next(mayAttach = false))
        assertEquals(Step.Renew, next())
        // With the surface destroyed too, the next one is new anyway.
        handover.onSurfaceDestroyed()
        handover.onSurfaceCreated()
        assertEquals(A, (next() as Step.Attach).slot)
    }

    @Test
    fun aDeadSlotTakesTheSurfaceWithIt() {
        for (phase in Phase.entries) {
            connected += A
            drawing(A)
            if (phase == Phase.DETACHING) show(B)
            if (phase == Phase.ATTACHING) {
                handover.onDetachAnswer((show(B) as Step.Detach).token, letGo = true)
                val attach = next() as Step.Attach
                assertFalse("not what was asked", handover.onDetachAnswer(attach.token, letGo = true))
                assertEquals(B, handover.holder)
                connected -= B
                handover.onSlotGone(B)
                connected += B
            } else {
                connected -= A
                handover.onSlotGone(A)
            }
            assertEquals("$phase", 0, handover.holder)
            assertEquals("$phase", Step.Renew, show(C))
            handover.onSurfaceDestroyed()
        }
        // The connection can go before anyone said so.
        connected += A
        drawing(A)
        connected -= A
        assertEquals(Step.Renew, show(B))
    }

    @Test
    fun aFailedAttachLeavesTheSurfaceFree() {
        handover.onSurfaceCreated()
        val first = show(A) as Step.Attach
        assertTrue(handover.onAttachAnswer(first.token, drawn = false))
        assertEquals(0, handover.holder)
        assertFalse("it has nothing of it", handover.suspect)
        assertNull("not past its attempts", next(mayAttach = false))
        val second = next() as Step.Attach
        assertFalse(handover.onAttachAnswer(first.token, drawn = true))
        assertTrue(handover.onAttachAnswer(second.token, drawn = true))
    }

    @Test
    fun aSlotThatCouldNotDrawGetsANewSurface() {
        handover.onSurfaceCreated()
        val first = show(A) as Step.Attach
        handover.giveUpSurface()
        assertFalse("still asked", handover.suspect)
        handover.onAttachAnswer(first.token, drawn = false)
        handover.giveUpSurface()
        assertNull("not before its time", next(mayAttach = false))
        assertEquals(Step.Renew, next())
        handover.onSurfaceDestroyed()
        handover.onSurfaceCreated()
        val second = next() as Step.Attach
        // Switched away meanwhile: its success comes too late, and it's asked to let go first.
        val detach = show(B) as Step.Detach
        assertFalse(handover.onAttachAnswer(second.token, drawn = true))
        assertTrue(handover.onDetachAnswer(detach.token, letGo = true))
        assertEquals(B, (next() as Step.Attach).slot)
    }

    @Test
    fun theOverlayStaysUntilARetryDraws() {
        drawing(A)
        handover.takeBack { ++tokens }?.let { handover.onDetachAnswer(it.token, letGo = true) }
        handover.onSurfaceDestroyed()
        handover.onSurfaceCreated()
        val first = next() as Step.Attach
        assertEquals("back from Home: over in a moment", A, handover.drawing)
        handover.onAttachAnswer(first.token, drawn = false)
        handover.giveUpSurface()
        assertEquals(Step.Renew, next())
        handover.onSurfaceDestroyed()
        handover.onSurfaceCreated()
        val second = next() as Step.Attach
        assertNull("no picture in the new surface yet", handover.drawing)
        handover.onAttachAnswer(second.token, drawn = true)
        assertEquals(A, handover.drawing)
        // The same for the next slot after one that was lost.
        handover.onSlotGone(A)
        assertEquals(Step.Renew, show(B))
        handover.onSurfaceDestroyed()
        handover.onSurfaceCreated()
        assertEquals(B, (next() as Step.Attach).slot)
        assertNull(handover.drawing)
    }

    @Test
    fun anAttachNobodyAnswersIsASurfaceLost() {
        handover.onSurfaceCreated()
        val attach = show(A) as Step.Attach
        assertEquals(Unanswered(A, Phase.ATTACHING), handover.onDeadline(attach.token))
        assertFalse(handover.onAttachAnswer(attach.token, drawn = true))
        assertEquals(Step.Renew, next())
    }

    @Test
    fun aDeadlineIsOnlyForItsOwnRequest() {
        drawing(A)
        assertNull("answered", handover.onDeadline(handover.token))
        val detach = show(B) as Step.Detach
        assertNull(handover.onDeadline(detach.token - 1))
        assertEquals(A, handover.holder)
    }

    @Test
    fun aSurfaceThatNeverRenewsIsUsedAgain() {
        drawing(A)
        val detach = show(B) as Step.Detach
        handover.onDeadline(detach.token)
        assertFalse("not asked for yet", handover.onRenewTimeout())
        assertEquals(Step.Renew, next())
        assertTrue(handover.onRenewTimeout())
        assertFalse(handover.onRenewTimeout())
        assertEquals(B, (next() as Step.Attach).slot)
        // Not after the new one came.
        handover.onDeadline(handover.token)
        assertEquals(Step.Renew, next())
        handover.onSurfaceDestroyed()
        handover.onSurfaceCreated()
        assertFalse(handover.onRenewTimeout())
    }

    @Test
    fun aShortSwitchShowsNoOverlay() {
        drawing(A)
        val detach = show(B) as Step.Detach
        assertEquals("A's last picture stays", A, handover.drawing)
        handover.onDetachAnswer(detach.token, letGo = true)
        val attach = next() as Step.Attach
        assertEquals(B, handover.drawing)
        assertFalse("an older request", handover.onSlow(detach.token))
        assertTrue(handover.onSlow(attach.token))
        assertNull(handover.drawing)
        handover.onAttachAnswer(attach.token, drawn = true)
        assertEquals(B, handover.drawing)
        assertFalse(handover.onSlow(attach.token))
    }

    @Test
    fun noTabTakesTheSurfaceBack() {
        drawing(A)
        val detach = show(0) as Step.Detach
        handover.onDetachAnswer(detach.token, letGo = true)
        assertNull(next())
        assertNull(handover.takeBack { ++tokens })
    }

    private companion object {
        const val A = 1
        const val B = 2
        const val C = 3
    }
}
