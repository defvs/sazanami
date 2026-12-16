package io.github.defvs.sazanami.library

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * What the Library asks of the player: play a list of tracks from one of them, and what is playing (the release
 * page's Play reads Pause while its release plays).
 *
 * TODO(player): the player agent's controller interface replaces [LibPlayer.current] once it is merged
 * (milestone `player-ready`); until then this placeholder plays nothing.
 */
interface LibPlayer {
    /** Plays [tracks] from [start] (each track row carries its release, cover and class). */
    fun play(tracks: List<TrackRow>, start: Int)

    /** Plays or pauses what is loaded. */
    fun toggle()

    /** The release of the track loaded, and whether it plays (or buffers), for the release page's Play/Pause. */
    val nowPlaying: StateFlow<NowPlaying?>

    companion object {
        // TODO(player): the player's controller.
        @Volatile
        var current: LibPlayer = NoPlayer
    }
}

/** The track loaded in the player. */
data class NowPlaying(val releaseId: String, val pcmId: String, val playing: Boolean)

/** The placeholder: no player yet. */
private object NoPlayer : LibPlayer {
    override fun play(tracks: List<TrackRow>, start: Int) = Unit
    override fun toggle() = Unit
    override val nowPlaying: StateFlow<NowPlaying?> = MutableStateFlow(null)
}
