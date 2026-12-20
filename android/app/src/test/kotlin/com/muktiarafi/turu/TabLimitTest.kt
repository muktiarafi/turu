package com.muktiarafi.turu

import com.muktiarafi.turu.models.SlotMode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TabLimitTest {
    private fun tab(id: Int, mode: SlotMode) = ShellTab(
        id = id,
        label = "Questwalker$id",
        busy = false,
        waits = null,
        down = null,
        mode = mode,
    )

    @Test
    fun protocolTabsBypassRuffleLimitUpToPool() {
        val fourRuffle = ShellTabs(
            tabs = listOf(
                tab(1, SlotMode.NORMAL),
                tab(2, SlotMode.NORMAL),
                tab(3, SlotMode.HEADLESS),
                tab(4, SlotMode.NORMAL),
            ),
            shown = 1,
            full = false,
            limit = 4,
            most = 9,
        )
        assertEquals(4, fourRuffle.ruffleCount)
        assertFalse(fourRuffle.hasProtocol)
        assertTrue(fourRuffle.ruffleFull)
        assertEquals(0, fourRuffle.freeFor(SlotMode.NORMAL))
        assertEquals(0, fourRuffle.freeFor(SlotMode.HEADLESS))
        assertEquals(5, fourRuffle.freeFor(SlotMode.PROTOCOL))
        assertTrue(fourRuffle.raisable)

        val fiveProtocol = ShellTabs(
            tabs = (1..5).map { tab(it, SlotMode.PROTOCOL) },
            shown = 1,
            full = false,
            limit = 4,
            most = 9,
        )
        assertEquals(0, fiveProtocol.ruffleCount)
        assertTrue(fiveProtocol.hasProtocol)
        assertFalse(fiveProtocol.ruffleFull)
        assertEquals(4, fiveProtocol.freeFor(SlotMode.NORMAL))
        assertEquals(4, fiveProtocol.freeFor(SlotMode.PROTOCOL))

        val poolFull = ShellTabs(
            tabs = (1..4).map { tab(it, SlotMode.NORMAL) } + (5..9).map { tab(it, SlotMode.PROTOCOL) },
            shown = 1,
            full = true,
            limit = 4,
            most = 9,
        )
        assertEquals(4, poolFull.ruffleCount)
        assertTrue(poolFull.ruffleFull)
        assertEquals(0, poolFull.freeFor(SlotMode.NORMAL))
        assertEquals(0, poolFull.freeFor(SlotMode.PROTOCOL))
        assertFalse(poolFull.raisable)
    }

    @Test
    fun tabLimitWarningDistinguishesRuffleFromHeadlessLite() {
        val warning = tabLimitWarning(tabs = 6, gb = 8)
        assertTrue("Ruffle" in warning)
        assertTrue("Headless Lite" in warning)
        assertTrue("8 GB" in warning)
    }
}
