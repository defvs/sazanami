package io.github.defvs.sazanami.library

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.State
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.player.PlayerRelease
import io.github.defvs.sazanami.player.PlayerState
import io.github.defvs.sazanami.player.PlayerTrack
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

/** The track loaded in the player: the release page's Play reads Pause while its release plays; rows mark it. */
@Immutable
data class NowPlaying(val releaseId: String, val pcmId: String, val playing: Boolean)

private fun PlayerState.now(): NowPlaying? = current?.let { NowPlaying(it.release?.id.orEmpty(), it.pcmId, playing) }

/** What the player has loaded, changing only when that track or play/pause changes (not with every event). */
@Composable
fun nowPlaying(): State<NowPlaying?> {
    val player = LocalAppServices.current.player
    val flow = remember(player) { player.state.map { it.now() }.distinctUntilChanged() }
    return flow.collectAsStateWithLifecycle(initialValue = remember(player) { player.state.value.now() })
}

/**
 * A track row for the player. [page]: the release page it was listed on, whose record (a version shown by
 * `?record=`) the node fetches it by and whose held cover the player shows.
 */
fun TrackRow.toPlayer(page: ReleasePage? = null): PlayerTrack = PlayerTrack(
    pcmId = pcmId,
    title = title.orEmpty(),
    artist = artist,
    seconds = seconds.takeIf { it > 0 },
    disc = disc,
    n = n,
    held = held,
    thumb = thumb ?: page?.thumb,
    cover = page?.files?.firstOrNull { it.role == "cover" && it.held && it.blob != null }?.blob,
    release = PlayerRelease(
        id = release.id.ifEmpty { page?.id.orEmpty() },
        title = release.title.ifEmpty { page?.title.orEmpty() },
        artist = release.artist.ifEmpty { page?.artist.orEmpty() },
        year = release.year ?: page?.year,
        record = page?.record,
    ),
)
