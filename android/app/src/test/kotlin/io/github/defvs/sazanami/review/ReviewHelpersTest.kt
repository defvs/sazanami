package io.github.defvs.sazanami.review

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReviewHelpersTest {
    private val music = "/storage/emulated/0/Music"
    private fun ready(sharing: Sharing? = null, sharedWith: SharedWith? = null, edit: Boolean = false) =
        ImportView(id = 1, path = "$music/Rips/A", state = "ready", sharing = sharing, sharedWith = sharedWith, edit = edit)

    @Test
    fun pathsUnderAFolder() {
        assertTrue(under("$music/Rips/A", music))
        assertTrue(under(music, "$music/"))
        assertFalse(under("/storage/emulated/0/Musical/A", music))
        assertEquals("A", baseName("$music/Rips/A/"))
        assertEquals("x.zip", baseName("x.zip"))
    }

    @Test
    fun noOfferBeforeReadyOrInEdit() {
        val s = Sharing("$music/Rips", library = true)
        assertNull(shareOffer(null, "", "", null))
        assertNull(shareOffer(ready(s).copy(state = "running"), "", "", null))
        assertNull(shareOffer(ready(s, edit = true), "", "", null))
        // A shared folder: nothing to offer.
        assertNull(shareOffer(ready(null), "", "", null))
    }

    @Test
    fun forEveryoneTheFolderIsSharedOrAdded() {
        val lib = shareOffer(ready(Sharing("$music/Rips", library = true)), "", "", null)!!
        assertEquals(ShareOffer.Kind.ShareLibrary, lib.kind)
        assertEquals(LibraryAdd("$music/Rips", shared = true, scan = true), lib.body)
        val add = shareOffer(ready(Sharing("/storage/emulated/0/Download/A", library = false, others = 3)), "", "", null)!!
        assertEquals(ShareOffer.Kind.AddLibrary, add.kind)
        assertEquals(3, add.others)
        assertEquals(LibraryAdd("/storage/emulated/0/Download/A", shared = true, scan = true), add.body)
    }

    @Test
    fun forAGroupTheHolderGainsTheGroup() {
        val holder = LibFolder(music, shared = false, groups = listOf("g1"))
        val o = shareOffer(ready(Sharing(music, library = true)), "g2", "Club", holder)!!
        assertEquals(ShareOffer.Kind.ShareLibraryGroup, o.kind)
        assertEquals("Club", o.group)
        assertEquals(LibraryAdd(music, shared = false, groups = listOf("g1", "g2"), scan = true), o.body)
        // Already shared with the group: nothing.
        assertNull(shareOffer(ready(null, SharedWith(music, groups = listOf("g2"))), "g2", "Club", holder))
    }

    @Test
    fun forAGroupAFolderOutsideTheLibraryIsAddedForItOnly() {
        val o = shareOffer(ready(Sharing("/storage/emulated/0/Download/A", library = false, others = 1)), "g2", "Club", null)!!
        assertEquals(ShareOffer.Kind.AddGroup, o.kind)
        assertEquals(LibraryAdd("/storage/emulated/0/Download/A", shared = false, groups = listOf("g2"), scan = true), o.body)
        // In the library but no holder known: nothing to offer.
        assertNull(shareOffer(ready(Sharing(music, library = true)), "g2", "Club", null))
    }

    @Test
    fun findingsRankBlockingFirst() {
        val ranks = listOf("info", "highlight", "warning", "blocking").map { Finding(severity = it).rank }
        assertEquals(listOf(3, 2, 1, 0), ranks)
    }

    @Test
    fun placesOfImports() {
        assertEquals("Download/Rips/A", reviewPlace("/storage/emulated/0/Download/Rips/A"))
        assertEquals("A.zip", reviewPlace("/data/user/0/io.github.defvs.sazanami/files/imports/5b1c/A/A.zip"))
        // The folder a ZIP's copy is in, which the share box offers.
        assertEquals("A", reviewPlace("/data/user/0/io.github.defvs.sazanami/files/imports/5b1c/A"))
        assertEquals("One night", reviewPlace("/data/user/0/io.github.defvs.sazanami/files/imports/5b1c/One night"))
        assertEquals("/somewhere/else", reviewPlace("/somewhere/else"))
    }
}
