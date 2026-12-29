package com.muktiarafi.turu

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SmallCoresTest {
    @Test
    fun onlySamsungsGroupCounts() {
        assertTrue(SmallCores.isGroup("/moderate\n"))
        // Where a tab belongs, on screen and off it, and what phones without cpusets say.
        for (other in listOf("/top-app\n", "/foreground\n", "/background\n", "/\n", "", null)) {
            assertFalse("$other", SmallCores.isGroup(other))
        }
    }

    @Test
    fun onlyTheLastRequestEndsARenewal() {
        val exit = SmallCoresExit()
        assertFalse("none under way", exit.end(0))
        exit.begin(slot = 1, token = 5)
        assertEquals(1, exit.slot)
        // Its time is up, and the shell asks again before the late answer to the first comes.
        assertTrue(exit.end(5))
        assertEquals(0, exit.slot)
        exit.begin(slot = 1, token = 6)
        assertFalse(exit.end(5))
        assertEquals(1, exit.slot)
        assertTrue(exit.end(6))
        assertFalse("answered already", exit.end(6))
    }

    @Test
    fun aGoneSlotRenewsNothing() {
        val exit = SmallCoresExit()
        exit.begin(slot = 2, token = 7)
        exit.forget(1)
        assertEquals("another slot's", 2, exit.slot)
        exit.forget(2)
        assertEquals(0, exit.slot)
        assertFalse(exit.end(7))
    }
}
