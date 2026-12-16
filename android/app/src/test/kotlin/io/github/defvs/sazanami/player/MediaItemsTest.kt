package io.github.defvs.sazanami.player

import androidx.media3.common.MediaItem
import io.github.defvs.sazanami.api.ApiJson
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class MediaItemsTest {
    private val track = PlayerTrack(
        pcmId = "c".repeat(64),
        title = "Ferry Bell",
        artist = "Kumo Sound Lab",
        seconds = 270.5,
        disc = 1,
        n = 3,
        thumb = "d".repeat(64),
        release = PlayerRelease("e".repeat(64), "Tidewater", "Kumo Sound Lab", 2019, "f".repeat(64)),
    )

    @Test
    fun aTrackTravelsWhole() {
        val item = MediaItems.of(track)
        assertEquals(track.pcmId, item.mediaId)
        assertEquals(PlayUri.of(track.pcmId), item.localConfiguration!!.uri)
        assertEquals("Ferry Bell", item.mediaMetadata.title)
        assertEquals("Tidewater", item.mediaMetadata.albumTitle)
        assertEquals(2019, item.mediaMetadata.releaseYear)
        assertEquals(270_500L, item.mediaMetadata.durationMs)
        assertEquals(MediaItems.artworkUri(track.thumb!!), item.mediaMetadata.artworkUri)
        assertEquals(track, MediaItems.track(item))
        // Across the session (a bundle), without its URI.
        val back = MediaItem.fromBundle(item.buildUpon().setUri(null as String?).build().toBundle())
        val resolved = MediaItems.resolved(back)!!
        assertEquals(PlayUri.of(track.pcmId), resolved.localConfiguration!!.uri)
        assertEquals(track, MediaItems.track(resolved))
    }

    @Test
    fun anItemFromElsewhereIsItsIdAlone() {
        val item = MediaItem.Builder().setMediaId(track.pcmId).build()
        assertEquals(PlayerTrack(track.pcmId), MediaItems.track(item))
        assertNull(MediaItems.track(MediaItem.Builder().setMediaId("not a track").build()))
        assertNull(MediaItems.artworkHash(PlayUri.of(track.pcmId)))
        assertEquals(track.thumb, MediaItems.artworkHash(MediaItems.artworkUri(track.thumb!!)))
    }

    @Test
    fun trackRowsDecode() {
        // A track row as the API gives it (SPEC §10, Rows).
        val row = """{"pcm_id":"${track.pcmId}","disc":1,"n":3,"title":"Ferry Bell","artist":"Kumo Sound Lab",
            "seconds":270.5,"size":123,"held":false,"class":"followed","thumb":"${track.thumb}","groups":[],
            "release":{"id":"${track.release!!.id}","title":"Tidewater","artist":"Kumo Sound Lab","year":2019}}"""
        val t = ApiJson.decodeFromString(PlayerTrack.serializer(), row)
        assertEquals(track.copy(release = track.release!!.copy(record = null)), t)
    }

    @Test
    fun times() {
        assertEquals("0:00", formatTime(0))
        assertEquals("4:30", formatTime(270_999))
        assertEquals("1:02:03", formatTime(3_723_000))
    }
}
