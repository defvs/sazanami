package io.github.defvs.sazanami.library

import io.github.defvs.sazanami.api.ApiJson
import java.time.ZoneOffset
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LibraryLogicTest {
    private val sources = listOf("public", "unsigned", "g1")

    private fun params(f: LibFilters, sort: Sort = Sort.Relevance, desc: Boolean = false, formats: List<String> = emptyList()) =
        browseParams(f, sort, desc, sources, formats).toMap()

    @Test
    fun noFiltersSendNothing() {
        assertEquals(emptyMap<String, String>(), params(LibFilters()))
    }

    @Test
    fun aHiddenClassSendsTheOthersWithLocalAndTrusted() {
        assertEquals("local,shared,unshared,own,trusted", params(LibFilters(hidden = setOf("net")))["show"])
        assertEquals("net,local,shared,unshared,own", params(LibFilters(hidden = setOf("trusted")))["show"])
    }

    @Test
    fun aSourceLeftOutSendsTheSourcesKept() {
        assertEquals("net,local,shared,unshared,own,trusted,public,group:g1", params(LibFilters(sourcesOff = setOf("unsigned")))["show"])
    }

    @Test
    fun nothingCanMatch() {
        val p = browseParams(LibFilters(sourcesOff = sources.toSet()), Sort.Relevance, false, sources, emptyList())
        assertEquals("none", p.toMap()["show"])
        assertTrue(matchesNothing(p))
        // Every Show choice off, and the unsigned releases left out too.
        val q = browseParams(LibFilters(hidden = SHOW_ORDER.toSet(), sourcesOff = setOf("unsigned")), Sort.Relevance, false, sources, emptyList())
        assertTrue(matchesNothing(q))
        assertFalse(matchesNothing(browseParams(LibFilters(hidden = setOf("net")), Sort.Relevance, false, sources, emptyList())))
    }

    @Test
    fun typesFormatsYearsAndSort() {
        val p = params(
            LibFilters(kindsOff = setOf("vinyl", "cassette"), formatsOff = setOf("24/96"), yearFrom = 1990, yearTo = 2000),
            Sort.Date, desc = true, formats = listOf("16/44.1", "24/96"),
        )
        assertEquals("cd,digital", p["type"])
        assertEquals("16/44.1", p["format"])
        assertEquals("1990", p["from"])
        assertEquals("2000", p["to"])
        assertEquals("date", p["sort"])
        assertEquals("true", p["desc"])
        assertEquals("none", params(LibFilters(kindsOff = KIND_ORDER.toSet()))["type"])
        // Relevance has no direction.
        assertEquals(null, params(LibFilters(), Sort.Relevance, desc = true)["desc"])
    }

    @Test
    fun queriesAndPathsAreEscaped() {
        assertEquals("/api/browse?q=a%20b%26c", withQuery("/api/browse", listOf("q" to "a b&c")))
        assertEquals("/api/browse", withQuery("/api/browse", emptyList()))
        assertEquals("/api/browse?kind=releases&offset=0", withQuery("/api/browse?kind=releases", listOf("offset" to "0")))
        assertEquals("ab12?record=cd34", releasePath("ab12?record=cd34"))
        assertEquals("a%2Fb", releasePath("a/b"))
    }

    @Test
    fun formatsAreOfferedByBitsThenRate() {
        assertEquals(listOf("16/44.1", "16/48", "24/44.1", "24/96"), offeredFormats(listOf("24/96", "16/48", "16/44.1"), setOf("24/44.1")))
    }

    @Test
    fun numbersAsTheDesktopWritesThem() {
        val l = Locale.US
        assertEquals("999 B", LibFmt.size(999, l))
        assertEquals("1.23 MB", LibFmt.size(1_234_567, l))
        assertEquals("12.3 GB", LibFmt.size(12_345_678_901, l))
        assertEquals("123 GB", LibFmt.size(123_456_789_012, l))
        assertEquals("", LibFmt.speed(0.5, l))
        assertEquals("1.50 kB/s", LibFmt.speed(1500.0, l))
        assertEquals("3:07", LibFmt.length(187.0))
        assertEquals("1:02:03", LibFmt.length(3723.0))
        assertEquals("48 min", LibFmt.total(48 * 60.0))
        assertEquals("1 h 12 min", LibFmt.total(72 * 60.0))
        assertEquals("16/44.1", LibFmt.format(16, 44100))
        assertEquals("24/96", LibFmt.format(24, 96000))
        assertEquals("", LibFmt.format(null, 44100))
        assertEquals("42.0 %", LibFmt.percent(0.42, l))
        assertEquals("100.0 %", LibFmt.percent(1.5, l))
        assertEquals("12,345", LibFmt.count(12345, l))
        assertEquals("2024-03-09", LibFmt.day(1_709_942_400_000, ZoneOffset.UTC))
        assertEquals("", LibFmt.day(null))
    }

    @Test
    fun namesAndPaths() {
        assertEquals("KS", LibFmt.initials("Kumo Sound Lab", null))
        assertEquals("MI", LibFmt.initials("mirelle", null))
        assertEquals("AB", LibFmt.initials(null, "szn1abcdef"))
        assertEquals("abcd ef01 2345 6789", LibFmt.userName(UserRow(key = "szn1x", fp = "abcdef0123456789ffff")))
        assertEquals("Mirelle", LibFmt.userName(UserRow(key = "szn1x", name = "Mirelle")))
        assertEquals("Music", LibFmt.folderName("/storage/emulated/0/Music/"))
        assertEquals("/storage/emulated/0/Music", LibFmt.path("/storage/emulated/0/Music/"))
    }

    @Test
    fun creditsSplitIntoLinks() {
        assertEquals(
            listOf("Kumo" to "Kumo", " feat. " to null, "Hikari" to "Hikari"),
            LibFmt.creditParts("Kumo feat. Hikari", listOf("Kumo", "Hikari")),
        )
        assertEquals(listOf("Odd & Co" to null), LibFmt.creditParts("Odd & Co", listOf("Missing")))
    }

    @Test
    fun picksLeaveHeldTracksOut() {
        val a = TrackRow(pcmId = "a", n = 1, release = ShortRelease(id = "r"))
        val b = TrackRow(pcmId = "b", n = 2, held = true, release = ShortRelease(id = "r"))
        val c = TrackRow(pcmId = "c", n = 3, release = ShortRelease(id = "r"))
        val picks = TrackPicks()
        picks.start(b)
        assertTrue(picks.on)
        assertEquals(0, picks.size)
        picks.all(listOf(a, b, c), true)
        assertEquals(listOf(a, c), picks.inOrder(listOf(c, b, a)).reversed())
        picks.toggle(a)
        assertFalse(a in picks)
        picks.end()
        assertFalse(picks.on)
        assertEquals(0, picks.size)
    }

    @Test
    fun aReleasePageParsesAndFillsItsTracks() {
        val text = """
            {"id":"r1","title":"Tidewater","artist":"Kumo Sound Lab","year":2019,"class":"net","thumb":"t1",
             "discs":[{"n":1,"tracks":[{"pcm_id":"p1","n":1,"title":"Ferry Bell","class":"","new":1}]}],
             "versions":[{"record":"e1","version":"v1","current":true,"signer":{"key":"szn1a","name":"Mirelle"},
               "log":{"score":100,"accuraterip":true}}],
             "notes":[{"id":"n1","kind":"metadata","fields":{"TITLE":"Tide"},"ts":1709942400000,"retractable":true}],
             "job":{"id":"j1","state":"rebuilding","bytes_done":5,"bytes_total":10},
             "also_on":[{"id":"r2","title":"Coast"}],"unknown":{"x":1}}
        """.trimIndent()
        val p = ApiJson.decodeFromString(ReleasePage.serializer(), text)
        val t = p.allTracks.single()
        assertEquals("r1", t.release.id)
        assertEquals("Tidewater", t.release.title)
        assertEquals("net", t.cls)
        assertEquals("t1", t.thumb)
        assertEquals("p1/r1/1/1", t.key)
        assertEquals(true, p.versions.single().log?.accuraterip)
        assertEquals("Tide", p.notes.single().fields["TITLE"])
        assertTrue(p.job!!.live)
        assertEquals("rebuilding", p.job.phase)
        assertEquals("r2", p.alsoOn.single().id)
    }

    @Test
    fun tracksForThePlayerCarryTheVersionShownAndItsCover() {
        val text = """
            {"id":"r1","record":"e2","title":"Tidewater","artist":"Kumo Sound Lab","year":2019,"thumb":"t1",
             "discs":[{"n":1,"tracks":[{"pcm_id":"p1","n":1,"title":"Ferry Bell","seconds":201.5}]}],
             "files":[{"path":"scan.jpg","role":"scan","blob":"b0","held":true},
                      {"path":"cover.jpg","role":"cover","blob":"b1","held":true}]}
        """.trimIndent()
        val p = ApiJson.decodeFromString(ReleasePage.serializer(), text)
        val t = p.allTracks.single().toPlayer(p)
        assertEquals("p1", t.pcmId)
        assertEquals("Ferry Bell", t.title)
        assertEquals("b1", t.cover)
        assertEquals("t1", t.thumb)
        assertEquals("r1", t.release?.id)
        assertEquals("e2", t.release?.record)
        assertEquals(2019, t.release?.year)
        // A row from a list: no page, no record or cover; an unknown length stays unknown.
        val row = TrackRow(pcmId = "p2", title = "Gull", release = ShortRelease(id = "r2", title = "Coast")).toPlayer()
        assertEquals(null, row.cover)
        assertEquals(null, row.release?.record)
        assertEquals(null, row.seconds)
        assertEquals("Coast", row.release?.title)
    }

    @Test
    fun jobPhases() {
        assertEquals("running", Job(id = "j").phase)
        assertEquals("paused", Job(id = "j", paused = true).phase)
        assertTrue(Job(id = "j", paused = true).live)
        assertFalse(Job(id = "j", state = "done").live)
    }
}
