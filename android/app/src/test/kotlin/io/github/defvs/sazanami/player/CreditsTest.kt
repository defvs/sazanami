package io.github.defvs.sazanami.player

import org.junit.Assert.assertEquals
import org.junit.Test

class CreditsTest {
    @Test
    fun splitsAsTheDesktopDoes() {
        assertEquals(listOf("A", "B", "C"), credits("A feat. B & C"))
        assertEquals(listOf("Alpha", "Beta"), credits("  Alpha, Beta "))
        assertEquals(listOf("Rock", "Roll"), credits("Rock and Roll"))
        assertEquals(listOf("Maozon"), credits("Maozon"))
        assertEquals(emptyList<String>(), credits("   "))
    }

    @Test
    fun artistFallsBackToTheRelease() {
        val r = PlayerRelease(id = "r", artist = "Band")
        assertEquals("Band", artistOf(PlayerTrack(pcmId = "p", release = r)))
        assertEquals("Solo", artistOf(PlayerTrack(pcmId = "p", artist = "Solo", release = r)))
    }
}
