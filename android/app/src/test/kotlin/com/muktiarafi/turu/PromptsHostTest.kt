package com.muktiarafi.turu

import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PromptsHostTest {
    @Test
    fun freezeOemNoteCoversTranssionColorOsAndGeneric() {
        val transsion = freezeOemNote(manufacturer = "ITEL MOBILE LIMITED", brand = "itel")
        assertTrue(transsion != null && "Phone Master" in transsion && "Power Marathon" in transsion)
        assertFalse('\u2014' in transsion!!)

        val infinix = freezeOemNote(manufacturer = "INFINIX MOBILITY LIMITED", brand = "Infinix")
        assertTrue(infinix != null && "Phone Master" in infinix)

        val tecno = freezeOemNote(manufacturer = "TECNO MOBILE LIMITED", brand = "TECNO")
        assertTrue(tecno != null && "Phone Master" in tecno)

        val colorOs = freezeOemNote(manufacturer = "OPPO", brand = "OPPO")
        assertTrue(colorOs != null && "App battery management" in colorOs)
        assertFalse('\u2014' in colorOs!!)

        assertNull(freezeOemNote(manufacturer = "Google", brand = "google"))
        assertNull(freezeOemNote(manufacturer = "Intel", brand = "Intel"))
        assertNull(freezeOemNote(manufacturer = null, brand = null))
    }
}
