package io.github.defvs.sazanami.downloads

import io.github.defvs.sazanami.api.ApiJson
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TransfersTest {
    private fun job(id: Long?, state: String, added: Long, title: String = "T$id", size: Long? = null, done: Long = 0, total: Long = 0, down: Double = 0.0) =
        Job(id = id, download = if (id == null) 9 else null, title = title, state = state, addedMs = added, size = size, bytesDone = done, bytesTotal = total, downRate = down, peerCount = JsonPrimitive(2))

    private val rows = TransferRow.all(
        listOf(
            job(1, "running", 100, "beta", size = 300, done = 50, total = 100, down = 5000.0),
            job(2, "paused", 200, "Alpha", size = 100),
            job(3, "done", 300, "gamma", size = 200),
            job(4, "failed", 400, "delta"),
            job(5, "cancelled", 500, "epsilon"),
            job(null, "orphaned", 50, "lost"),
        ),
        listOf(Upload(id = "u1", state = "uploading", startedMs = 600, release = UploadRelease(title = "up"))),
    )

    @Test
    fun keysAreUniqueAndStable() {
        assertEquals(listOf("d:1", "d:2", "d:3", "d:4", "d:5", "o:9", "u:u1"), rows.map { it.key })
    }

    @Test
    fun eachRowHasItsFilter() {
        val n = Transfers.counts(rows)
        assertEquals(7, n[TransferFilter.All])
        assertEquals(2, n[TransferFilter.Downloading]) // running and the orphan
        assertEquals(1, n[TransferFilter.Paused])
        assertEquals(1, n[TransferFilter.Done])
        assertEquals(1, n[TransferFilter.Failed])
        assertEquals(1, n[TransferFilter.Cancelled])
        assertEquals(1, n[TransferFilter.Uploading])
    }

    @Test
    fun newestFirstByDefault() {
        assertEquals(listOf("u:u1", "d:5", "d:4", "d:3", "d:2", "d:1", "o:9"), Transfers.view(rows, TransferFilter.All).map { it.key })
        assertEquals(listOf("d:1", "o:9"), Transfers.view(rows, TransferFilter.Downloading).map { it.key })
    }

    @Test
    fun namesSortWithoutCase() {
        val names = Transfers.view(rows, TransferFilter.All, TransferSort.Name, descending = false).map { it.title }
        assertEquals(listOf("Alpha", "beta", "delta", "epsilon", "gamma", "lost", "up"), names)
    }

    @Test
    fun rowsWithoutAValueGoLastEitherWay() {
        val up = Transfers.view(rows, TransferFilter.All, TransferSort.Size, descending = false).map { it.key }
        assertEquals(listOf("d:2", "d:3", "d:1"), up.take(3))
        val down = Transfers.view(rows, TransferFilter.All, TransferSort.Size, descending = true).map { it.key }
        assertEquals(listOf("d:1", "d:3", "d:2"), down.take(3))
        // Progress: uploads have none.
        assertEquals("u:u1", Transfers.view(rows, TransferFilter.All, TransferSort.Progress).last().key)
    }

    @Test
    fun progressSpeedsAndActions() {
        val running = rows.first { it.key == "d:1" }
        assertEquals(0.5, running.fraction!!, 1e-9)
        assertEquals(5000.0, running.down, 0.0)
        assertTrue(running.canPause && running.canCancel && !running.canResume)
        val paused = rows.first { it.key == "d:2" }
        assertTrue(paused.canResume && paused.canCancel && !paused.canPause)
        assertEquals(0.0, paused.down, 0.0)
        assertEquals(1.0, rows.first { it.key == "d:3" }.fraction!!, 0.0)
        val orphan = rows.first { it.key == "o:9" }
        assertTrue(orphan.isOrphan)
        assertFalse(orphan.canPause || orphan.canResume || orphan.canCancel)
        val upload = rows.first { it.isUpload }
        assertNull(upload.fraction)
        assertFalse(upload.finished)
        assertEquals(listOf("d:3", "d:4", "d:5"), rows.filter { it.finished }.map { it.key })
    }

    @Test
    fun onlyAFinishedDownloadOpensItsFolder() {
        val done = TransferRow.of(Job(id = 1, state = "done", output = "", outDir = "/storage/emulated/0/Music"))
        assertEquals("/storage/emulated/0/Music", done.openable)
        assertNull(TransferRow.of(Job(id = 1, state = "running", outDir = "/x")).openable)
    }

    @Test
    fun jobReferences() {
        assertEquals(JobRef.Download("12"), JobRef.parse("d:12"))
        assertEquals(JobRef.Download("12"), JobRef.parse("12"))
        assertEquals(JobRef.Orphan(9), JobRef.parse("o:9"))
        assertEquals(JobRef.Upload("ab"), JobRef.parse("u:ab"))
    }

    @Test
    fun theFolderAllFilesShare() {
        assertEquals("A", commonTop(listOf("A/x", "A/B/y")))
        assertEquals("", commonTop(listOf("A/x", "B/y")))
        assertEquals("", commonTop(listOf("x", "y")))
        assertEquals("", commonTop(emptyList()))
    }

    @Test
    fun templateErrorsReadAsSentences() {
        assertEquals(
            "Unknown placeholder %foo%",
            templateReason("download_name: unknown placeholder %foo%; the placeholders are %artist% %title%"),
        )
        assertEquals(
            "Unknown placeholder %foo%",
            templateReason("the name template \"%artist%/%foo%\": unknown placeholder %foo%; the placeholders are %artist%"),
        )
        assertEquals("", templateReason(null))
    }

    @Test
    fun aJobsDetailsCountThePeersThatGavePieces() {
        val list = ApiJson.decodeFromString(Job.serializer(), """{"id":1,"state":"running","peers":3}""")
        assertEquals(3, list.peers)
        // The details list the peers that sent pieces and those fetching from this node (no pieces given).
        val detail = ApiJson.decodeFromString(
            Job.serializer(),
            """{"id":1,"state":"running","peers":[{"peer":"a","pieces":4},{"peer":"b","pieces":0,"up_rate":9},{"peer":"c","pieces":1}]}""",
        )
        assertEquals(2, detail.peers)
    }
}
