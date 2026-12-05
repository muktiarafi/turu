package com.muktiarafi.turu

import com.muktiarafi.turu.models.ShellAction
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Usage's sums (Usage.kt) and the reading the Rust side hands the activity. */
class UsageTest {
    private val mb = 1024L * 1024L
    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun readsPssFromSmapsRollup() {
        val text = """
            00400000-ffffffff ---p 00000000 00:00 0                                  [rollup]
            Rss:              512000 kB
            Pss:              409600 kB
            Pss_Anon:         300000 kB
            Pss_File:         100000 kB
        """.trimIndent()
        assertEquals(400L * mb, parsePss(text))
        // Pss_Anon isn't Pss.
        assertNull(parsePss("Pss_Anon: 300000 kB\n"))
        assertNull(parsePss(""))
    }

    @Test
    fun cpuIsTheShareOfAllCores() {
        val before = ProcReading(null, 10_000, at = 0)
        // 2 s of CPU in 2 s on 4 cores: one core's worth, a quarter of the phone.
        assertEquals(25f, cpuShare(before, ProcReading(null, 12_000, at = 2_000), cores = 4)!!, 0.01f)
        // Never past the whole phone.
        assertEquals(100f, cpuShare(before, ProcReading(null, 30_000, at = 2_000), cores = 4)!!, 0.01f)
        // Started again (its time went down), no time passed, or no CPU time: unknown.
        assertNull(cpuShare(before, ProcReading(null, 500, at = 2_000), cores = 4))
        assertNull(cpuShare(before, ProcReading(null, 12_000, at = 0), cores = 4))
        assertNull(cpuShare(before, ProcReading(null, null, at = 2_000), cores = 4))
    }

    @Test
    fun totalsAddUpAndWaitForEveryShare() {
        val before = mapOf(0 to ProcReading(50 * mb, 1_000, 0), 1 to ProcReading(400 * mb, 5_000, 0))
        val now = mapOf(0 to ProcReading(50 * mb, 1_080, 2_000), 1 to ProcReading(420 * mb, 6_000, 2_000), 2 to ProcReading(null, 3_000, 2_000))
        val (rows, memory, cpu) = totals(now, before, cores = 8)
        assertEquals(listOf(0, 1, 2), rows.map { it.slot })
        // Slot 2 gave no PSS: its memory is unknown, and not counted.
        assertEquals(470 * mb, memory)
        assertNull(rows[2].memory)
        // Slot 2 has no reading before: no total CPU yet.
        assertNull(cpu)
        val (_, _, settled) = totals(now - 2, before, cores = 8)
        // (80 + 1000) ms over 2 s on 8 cores.
        assertEquals(6.75f, settled!!, 0.01f)
    }

    @Test
    fun theHourAddsUpTheTabsOwnMinutes() {
        val minute = MINUTE_MS
        // Tab 1 every minute from 0, tab 2 from minute 2, half a minute off the grid; 4 cores.
        val one = (0..5).map { ProcReading(100 * mb, it * 6_000L, at = it * minute) }
        val two = (2..5).map { ProcReading(200 * mb, it * 12_000L, at = it * minute + 30_000) }
        val hour = lastHour(mapOf(1 to one, 2 to two), shellPss = 50 * mb, cores = 4, now = 6 * minute)
        // The empty minutes before tab 1's first are left out: minutes 0 to 6.
        assertEquals((0..6).map { it * minute }, hour.map { it.at })
        // Tab 2 wasn't there before minute 3 (its first reading is at 2:30).
        assertEquals(150 * mb, hour[2].memory)
        assertEquals(350 * mb, hour[3].memory)
        // 6 s a minute on 4 cores is 2.5%; with tab 2's 12 s, 7.5%.
        assertEquals(2.5f, hour[1].cpu!!, 0.01f)
        assertEquals(7.5f, hour[4].cpu!!, 0.01f)
        // Tab 2's first reading has none before it: no total CPU that minute (3), its memory counts.
        assertNull(hour[3].cpu)
        // The first point has no CPU either.
        assertNull(hour[0].cpu)
    }

    @Test
    fun aMissingMinuteIsAGapNotADip() {
        val minute = MINUTE_MS
        val one = (0..9).map { ProcReading(100 * mb, it * 6_000L, at = it * minute) }
        // Tab 2 missed minutes 4 to 6 (paused, say): nothing in the minute and a half before 6.
        val two = (0..9).filter { it !in 4..6 }.map { ProcReading(200 * mb, it * 6_000L, at = it * minute + 1_000) }
        val hour = lastHour(mapOf(1 to one, 2 to two), shellPss = null, cores = 4, now = 9 * minute)
        assertNull(hour[5].memory)
        assertNull(hour[6].memory)
        // 7:01 is after minute 7: back from minute 8.
        assertNull(hour[7].memory)
        assertEquals(300 * mb, hour[8].memory)
        // A reading late for its minute still counts for the next (3:01 for minute 4).
        assertEquals(300 * mb, hour[4].memory)
        // A tab whose readings stopped (its hour not given this time) leaves gaps, not a dip.
        val stale = lastHour(mapOf(1 to one, 2 to two.take(3)), shellPss = null, cores = 4, now = 9 * minute)
        assertNull(stale[8].memory)
        // A tab with no reading yet is a gap at the newest minute only.
        val fresh = lastHour(mapOf(1 to one, 2 to emptyList()), shellPss = null, cores = 4, now = 9 * minute)
        assertEquals(100 * mb, fresh[8].memory)
        assertNull(fresh[9].memory)
    }

    @Test
    fun theUsageHourActionDecodes() {
        val text = """[{"kind":"usage_hour","slot":2,"minutes":[{"atMs":60000,"pss":1024,"cpuMs":null}]}]"""
        val action = json.decodeFromString(ListSerializer(ShellAction.JsonSerializer), text).single() as ShellAction.usage_hour
        assertEquals(2u, action.slot)
        assertEquals(60_000uL, action.minutes.single().atMs)
        assertNull(action.minutes.single().cpuMs)
    }

    @Test
    fun figuresReadAsWords() {
        assertEquals("640 MB", formatBytes(640 * mb))
        assertEquals("1.6 GB", formatBytes(1638 * mb))
        assertEquals("0%", formatCpu(0f))
        assertEquals("<1%", formatCpu(0.4f))
        assertEquals("38%", formatCpu(38.9f))
    }

    @Test
    fun theUsageActionDecodes() {
        val text = """[{"kind":"usage","slot":3,"usage":{"pss":419430400,"cpuMs":12345}}]"""
        val action = json.decodeFromString(ListSerializer(ShellAction.JsonSerializer), text).single() as ShellAction.usage
        assertEquals(3u, action.slot)
        assertEquals(400uL * 1024uL * 1024uL, action.usage.pss)
        assertEquals(12_345uL, action.usage.cpuMs)
    }
}
