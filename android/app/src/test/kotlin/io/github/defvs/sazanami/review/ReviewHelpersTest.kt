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
    fun aZipPickedAloneOffersTheFolderHoldingIt() {
        val mount = "/szn-picked/0123456789abcdef"
        val o = shareOffer(ready(Sharing(mount, library = false)), "", "", null)!!
        assertEquals(ShareOffer.Kind.AddLibrary, o.kind)
        assertTrue(o.picked)
        val g = shareOffer(ready(Sharing(mount, library = false)), "g2", "Club", null)!!
        assertTrue(g.picked)
        assertFalse(shareOffer(ready(Sharing("/storage/emulated/0/Download/A", library = false)), "", "", null)!!.picked)
    }

    @Test
    fun findingsRankBlockingFirst() {
        val ranks = listOf("info", "highlight", "warning", "blocking").map { Finding(severity = it).rank }
        assertEquals(listOf(3, 2, 1, 0), ranks)
    }

    @Test
    fun placesOfImports() {
        assertEquals("Download/Rips/A", reviewPlace("/storage/emulated/0/Download/Rips/A"))
        // A ZIP picked alone by its name; its mount has none, and the share box names the ZIP instead.
        assertEquals("A.zip", reviewPlace("/szn-picked/0123456789abcdef/A.zip"))
        assertEquals("", reviewPlace("/szn-picked/0123456789abcdef"))
        assertEquals("A.zip", sharePlace("/szn-picked/0123456789abcdef", "/szn-picked/0123456789abcdef/A.zip"))
        assertEquals("Download/A", sharePlace("/storage/emulated/0/Download/A", "/storage/emulated/0/Download/A"))
        assertEquals("/somewhere/else", reviewPlace("/somewhere/else"))
    }
}
