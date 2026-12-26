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
            most = 20,
            ruffleMost = 9,
        )
        assertEquals(4, fourRuffle.ruffleCount)
        assertFalse(fourRuffle.hasProtocol)
        assertTrue(fourRuffle.ruffleFull)
        assertEquals(0, fourRuffle.freeFor(SlotMode.NORMAL))
        assertEquals(0, fourRuffle.freeFor(SlotMode.HEADLESS))
        assertEquals(16, fourRuffle.freeFor(SlotMode.PROTOCOL))
        assertTrue(fourRuffle.raisable)

        val fiveProtocol = ShellTabs(
            tabs = (1..5).map { tab(it, SlotMode.PROTOCOL) },
            shown = 1,
            full = false,
            limit = 4,
            most = 20,
            ruffleMost = 9,
        )
        assertEquals(0, fiveProtocol.ruffleCount)
        assertTrue(fiveProtocol.hasProtocol)
        assertFalse(fiveProtocol.ruffleFull)
        assertEquals(4, fiveProtocol.freeFor(SlotMode.NORMAL))
        assertEquals(15, fiveProtocol.freeFor(SlotMode.PROTOCOL))

        val poolFull = ShellTabs(
            tabs = (1..4).map { tab(it, SlotMode.NORMAL) } + (5..20).map { tab(it, SlotMode.PROTOCOL) },
            shown = 1,
            full = true,
            limit = 4,
            most = 20,
            ruffleMost = 9,
        )
        assertEquals(4, poolFull.ruffleCount)
        assertTrue(poolFull.ruffleFull)
        assertEquals(0, poolFull.freeFor(SlotMode.NORMAL))
        assertEquals(0, poolFull.freeFor(SlotMode.PROTOCOL))
        assertFalse(poolFull.raisable)
        assertFalse(poolFull.ruffleAtMost)
    }

    @Test
    fun ruffleStopsAtItsMostWithSlotsLeftForNoFlash() {
        val nineRuffle = ShellTabs(
            tabs = (1..9).map { tab(it, SlotMode.NORMAL) },
            shown = 1,
            full = false,
            limit = 9,
            most = 20,
            ruffleMost = 9,
        )
        assertTrue(nineRuffle.ruffleFull)
        assertTrue(nineRuffle.ruffleAtMost)
        assertFalse(nineRuffle.raisable)
        assertEquals(0, nineRuffle.freeFor(SlotMode.NORMAL))
        assertEquals(11, nineRuffle.freeFor(SlotMode.PROTOCOL))

        // Tab Limit lowered under the nine open: raising it again would open no tenth.
        val lowered = nineRuffle.copy(limit = 4)
        assertTrue(lowered.ruffleAtMost)
        assertFalse(lowered.raisable)

        // Lowered with fewer open: raising it helps.
        val five = lowered.copy(tabs = nineRuffle.tabs.take(5))
        assertTrue(five.raisable)
        assertFalse(five.ruffleAtMost)
    }

    @Test
    fun countsAndNoticesNameTheLimitThatApplies() {
        fun ruffle(n: Int, limit: Int) = ShellTabs(tabs = (1..n).map { tab(it, SlotMode.NORMAL) }, limit = limit)
        assertEquals("4 of 4 tabs open", ruffle(4, limit = 4).countText(SlotMode.NORMAL))
        assertEquals("4 of 20 tabs open", ruffle(4, limit = 4).countText(SlotMode.PROTOCOL))
        assertTrue("Ruffle Tab Limit (4)" in ruffle(4, limit = 4).ruffleFullNotice)
        assertTrue("raise the limit" in ruffle(4, limit = 4).ruffleFullNotice)

        // Tab Limit lowered under the tabs open: never "6 of 4".
        val lowered = ruffle(6, limit = 4)
        assertEquals("6 of 9 tabs open", lowered.countText(SlotMode.NORMAL))
        val mixed = lowered.copy(tabs = lowered.tabs + tab(7, SlotMode.PROTOCOL))
        assertEquals("6 of 9 Ruffle tabs", mixed.countText(SlotMode.HEADLESS))

        // At the most Ruffle tabs, raising the limit isn't offered.
        val most = ruffle(9, limit = 9).ruffleFullNotice
        assertTrue(most.startsWith("9 Ruffle tabs are open"))
        assertFalse("raise" in most)
    }

    @Test
    fun tabLimitWarningDistinguishesRuffleFromNoFlash() {
        val warning = tabLimitWarning(tabs = 6, gb = 8)
        assertTrue("Ruffle" in warning)
        assertTrue("No Flash" in warning)
        assertTrue("8 GB" in warning)
    }
}
