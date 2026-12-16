package io.github.defvs.sazanami.player

import android.net.Uri
import android.os.Bundle
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import io.github.defvs.sazanami.api.ApiJson

/**
 * [PlayerTrack]s as Media3 items, and back. The track travels whole in the metadata's extras (the controller to
 * session hop drops an item's URI: the session sets it again, [resolved]); the title, artist, release and artwork
 * are set for the notification, the lock screen and other controllers (Bluetooth, Wear, Auto).
 */
object MediaItems {
    private const val TRACK = "szn.track"

    /** Artwork URIs: `szn://image/<blob>`, loaded through the API by [ArtworkLoader]. */
    fun artworkUri(hash: String): Uri = Uri.Builder().scheme(PlayUri.SCHEME).authority("image").appendPath(hash).build()

    fun artworkHash(uri: Uri): String? =
        uri.takeIf { it.scheme == PlayUri.SCHEME && it.authority == "image" }?.lastPathSegment
            ?.takeIf { h -> h.length == 64 && h.all { it in '0'..'9' || it in 'a'..'f' } }

    /** The item the session plays: its URI set. */
    fun of(t: PlayerTrack): MediaItem = MediaItem.Builder()
        .setMediaId(t.pcmId)
        .setUri(PlayUri.of(t.pcmId))
        .setMediaMetadata(metadata(t))
        .build()

    /** An item as a controller sent it: rebuilt from its track (or its media ID alone), with its URI. */
    fun resolved(item: MediaItem): MediaItem? {
        val t = track(item) ?: return null
        return of(t)
    }

    /** The track an item carries. */
    fun track(item: MediaItem): PlayerTrack? {
        item.mediaMetadata.extras?.getString(TRACK)?.let { json ->
            try {
                return ApiJson.decodeFromString(PlayerTrack.serializer(), json)
            } catch (_: Exception) {
                // An item from elsewhere: its ID alone.
            }
        }
        return item.mediaId.takeIf(PlayUri::isTrackId)?.let { id ->
            val m = item.mediaMetadata
            PlayerTrack(id, title = m.title?.toString().orEmpty(), artist = m.artist?.toString().orEmpty())
        }
    }

    private fun metadata(t: PlayerTrack): MediaMetadata {
        val r = t.release
        return MediaMetadata.Builder()
            .setTitle(t.title.ifEmpty { null })
            .setDisplayTitle(t.title.ifEmpty { null })
            .setArtist(t.artist.ifEmpty { r?.artist })
            .setAlbumTitle(r?.title)
            .setAlbumArtist(r?.artist)
            .setTrackNumber(t.n)
            .setDiscNumber(t.disc)
            .setReleaseYear(r?.year)
            .setDurationMs(t.seconds?.let { (it * 1000).toLong() })
            .setArtworkUri(t.picture?.let(::artworkUri))
            .setIsBrowsable(false)
            .setIsPlayable(true)
            .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
            .setExtras(Bundle().apply { putString(TRACK, ApiJson.encodeToString(PlayerTrack.serializer(), t)) })
            .build()
    }
}
