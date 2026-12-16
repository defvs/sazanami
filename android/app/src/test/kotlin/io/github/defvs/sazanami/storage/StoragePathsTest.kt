package io.github.defvs.sazanami.storage

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StoragePathsTest {
    private val volumes = mapOf("primary" to "/storage/emulated/0", "1A2B-3C4D" to "/storage/1A2B-3C4D")

    @Test
    fun documentIdsAreDevicePaths() {
        assertEquals("/storage/emulated/0/Music", StoragePaths.pathOf("primary:Music", volumes))
        assertEquals("/storage/emulated/0/Music/Sazanami", StoragePaths.pathOf("primary:Music/Sazanami/", volumes))
        assertEquals("/storage/1A2B-3C4D/Music", StoragePaths.pathOf("1A2B-3C4D:Music", volumes))
        assertEquals("/storage/emulated/0/Documents/keys", StoragePaths.pathOf("home:keys", volumes))
        assertEquals("/storage/emulated/0", StoragePaths.pathOf("primary:", volumes))
        // An SD card taken out, and IDs of no volume.
        assertNull(StoragePaths.pathOf("9999-0000:Music", volumes))
        assertNull(StoragePaths.pathOf("Music", volumes))
        assertNull(StoragePaths.pathOf(":Music", volumes))
    }

    @Test
    fun pathsGoBackToDocumentIds() {
        assertEquals("primary:Music/Sazanami", StoragePaths.docIdOf("/storage/emulated/0/Music/Sazanami", volumes))
        assertEquals("1A2B-3C4D:Music", StoragePaths.docIdOf("/storage/1A2B-3C4D/Music/", volumes))
        assertEquals("primary:", StoragePaths.docIdOf("/storage/emulated/0", volumes))
        assertNull(StoragePaths.docIdOf("/storage/emulated/01/Music", volumes))
        assertNull(StoragePaths.docIdOf("/data/user/0", volumes))
        for (id in listOf("primary:Music", "1A2B-3C4D:A/B c (1)")) {
            assertEquals(id, StoragePaths.docIdOf(StoragePaths.pathOf(id, volumes)!!, volumes))
        }
    }

    @Test
    fun volumeRootsAreKnown() {
        assertTrue(StoragePaths.isVolumeRoot("primary:"))
        assertTrue(StoragePaths.isVolumeRoot("1A2B-3C4D:"))
        assertTrue(StoragePaths.isVolumeRoot("1A2B-3C4D:/"))
        assertFalse(StoragePaths.isVolumeRoot("primary:Music"))
        assertFalse(StoragePaths.isVolumeRoot("home:"))
        assertFalse(StoragePaths.isVolumeRoot("nothing"))
    }
}
