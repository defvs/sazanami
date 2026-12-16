package io.github.defvs.sazanami.player

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

/**
 * The player's test commands for debug builds (see the core DebugHooks for how to send them):
 *
 * - `szn.play` `<release>`: plays a release; `<release>` is its id, or `q:<words>` for the first release a search
 *   finds; `<release>/<pcm_id>` starts at that track;
 * - `szn.playNext`, `szn.addToQueue` `<release>`: its tracks after the current one, or at the end of the queue;
 * - `szn.player` `toggle|pause|resume|next|previous|stop|open|state|seek:<ms>|skip:<index>|shuffle:on|off|
 *   repeat:off|all|one`;
 * - `szn.follow` `<key>`: follows a key (`POST /api/follow`), to see another test node's releases.
 *
 * Outcomes go to logcat, tag `szn-debug`.
 */
internal object PlayerDebugHooks {
    private const val TAG = "szn-debug"

    @Serializable
    private data class FollowBody(val key: String)

    @Serializable
    private data class Page(val items: List<Row> = emptyList())

    @Serializable
    private data class Row(val id: String)

    @Serializable
    private data class ReleaseTracks(val discs: List<Disc> = emptyList()) {
        @Serializable
        data class Disc(val tracks: List<PlayerTrack> = emptyList())
    }

    fun handle(activity: Activity, services: AppServices, intent: Intent) {
        val scope = (activity as ComponentActivity).lifecycleScope
        val player = services.player
        intent.getStringExtra("szn.play")?.let { arg ->
            scope.launch {
                services.node.awaitStarted()
                val (release, track) = resolve(services, arg) ?: return@launch
                Log.i(TAG, "play: $release from ${track ?: "the first track"}")
                player.playRelease(release, track)
            }
        }
        for (extra in listOf("szn.playNext", "szn.addToQueue")) {
            intent.getStringExtra(extra)?.let { arg ->
                scope.launch {
                    services.node.awaitStarted()
                    val (release, _) = resolve(services, arg) ?: return@launch
                    val tracks = when (val r = services.api.get<ReleaseTracks>("/api/release/$release")) {
                        is ApiResult.Ok -> r.value.discs.flatMap { it.tracks }
                        is ApiResult.Failure -> {
                            Log.w(TAG, "$extra: ${r.message}")
                            return@launch
                        }
                    }
                    Log.i(TAG, "$extra: ${tracks.size} tracks of $release")
                    if (extra == "szn.playNext") player.playNext(tracks) else player.addToQueue(tracks)
                }
            }
        }
        intent.getStringExtra("szn.follow")?.let { key ->
            scope.launch {
                services.node.awaitStarted()
                when (val r = services.api.post<JsonObject, FollowBody>("/api/follow", FollowBody(key))) {
                    is ApiResult.Ok -> Log.i(TAG, "follow: $key")
                    is ApiResult.Failure -> Log.w(TAG, "follow: ${r.message}")
                }
            }
        }
        intent.getStringExtra("szn.player")?.let { cmd ->
            val (name, value) = cmd.substringBefore(':') to cmd.substringAfter(':', "")
            when (name) {
                "toggle" -> player.toggle()
                "pause" -> player.pause()
                "resume" -> player.resume()
                "next" -> player.next()
                "previous" -> player.previous()
                "stop" -> player.stop()
                "open" -> services.navRequests.open(Route.Player)
                "seek" -> value.toLongOrNull()?.let(player::seekTo)
                "skip" -> value.toIntOrNull()?.let(player::skipTo)
                "shuffle" -> player.setShuffle(value == "on")
                "repeat" -> RepeatMode.entries.firstOrNull { it.name.equals(value, true) }?.let(player::setRepeat)
                "state" -> Unit
                else -> Log.w(TAG, "player: unknown command $cmd")
            }
            val s = player.state.value
            val p = player.progress.value
            Log.i(
                TAG,
                "player: ${s.index + 1}/${s.queue.size} ${s.current?.title} playing=${s.playing} " +
                    "buffering=${s.buffering} ended=${s.ended} error=${s.error} shuffle=${s.shuffle} " +
                    "repeat=${s.repeat} at=${p.positionMs}/${p.durationMs} arrived=${p.arrived}",
            )
        }
    }

    /** A release argument: its id (and a track), or the first release found by `q:<words>`. */
    private suspend fun resolve(services: AppServices, arg: String): Pair<String, String?>? {
        if (!arg.startsWith("q:")) return arg.substringBefore('/') to arg.substringAfter('/', "").ifEmpty { null }
        val q = Uri.encode(arg.removePrefix("q:"))
        return when (val r = services.api.get<Page>("/api/browse?kind=releases&q=$q&limit=1")) {
            is ApiResult.Ok -> r.value.items.firstOrNull()?.let { it.id to null }
                ?: null.also { Log.w(TAG, "play: no release for $arg") }
            is ApiResult.Failure -> null.also { Log.w(TAG, "play: ${r.message}") }
        }
    }
}
