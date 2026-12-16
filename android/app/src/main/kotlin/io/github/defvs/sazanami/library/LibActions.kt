package io.github.defvs.sazanami.library

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.platform.LocalContext
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.player.PlayerController
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

/** Sync now (the Library menu): one sync round, its outcome in words. */
object LibSync {
    private val running = MutableStateFlow(false)

    /** Whether a sync asked from here runs (the Library's bar shows a progress line). */
    val syncing: StateFlow<Boolean> = running

    /** Syncs; "Synced with 3 peers, 5 new entries", "No peers to sync with", or the failure. */
    suspend fun run(api: SznApi, context: Context): String {
        if (running.value) return ""
        running.value = true
        try {
            return when (val r = api.post<SyncAnswer>("/api/sync")) {
                is ApiResult.Failure -> r.message
                is ApiResult.Ok -> {
                    val peers = r.value.peers.size
                    val stored = r.value.stored
                    if (stored > 0) LibState.touch()
                    if (peers == 0) {
                        context.getString(R.string.lib_sync_none)
                    } else {
                        val res = context.resources
                        val with = res.getQuantityString(R.plurals.lib_sync_peers, peers, LibFmt.count(peers.toLong()))
                        val what = if (stored > 0) {
                            res.getQuantityString(R.plurals.lib_sync_new, stored, LibFmt.count(stored.toLong()))
                        } else {
                            context.getString(R.string.lib_sync_nothing)
                        }
                        context.getString(R.string.lib_synced, with, what)
                    }
                }
            }
        } finally {
            running.value = false
        }
    }
}

/**
 * Downloads of chosen tracks. The download page (ui-dl's `Route.DownloadPage`) takes a release only.
 *
 * TODO(ui-dl): a download page for chosen tracks (of one release, or of several, as the desktop's download window
 * takes them); until then the release's download page opens, with all its tracks.
 */
object LibDownloads {
    fun openTracks(nav: Navigator, tracks: List<TrackRow>) {
        val rel = tracks.firstOrNull()?.release?.id ?: return
        nav.navigate(Route.DownloadPage(rel))
    }
}

/** What the library's pages do: open pages, play, download, sign, edit, copy. */
class LibActions(
    val nav: Navigator,
    val api: SznApi,
    private val player: PlayerController,
    val scope: CoroutineScope,
    val snackbar: SnackbarHostState,
    val context: Context,
    /** Opened from the Library's list (on a tablet the page replaces the one beside the list). */
    private val fromList: Boolean,
) {
    private fun open(route: Route) {
        if (fromList) nav.popTo(Route.Library)
        nav.navigate(route)
    }

    fun openRelease(id: String, record: String? = null) = open(Route.Release(if (record == null) id else "$id?record=$record"))

    fun openArtist(name: String) = open(Route.Artist(name))

    fun openUser(key: String) = open(Route.User(key))

    fun say(text: String) {
        if (text.isEmpty()) return
        scope.launch { snackbar.showSnackbar(text) }
    }

    /** Plays [tracks] from [start]; [page]: the release page they are listed on (its record and cover). */
    fun play(tracks: List<TrackRow>, start: Int, page: ReleasePage? = null) {
        if (tracks.isEmpty()) {
            say(context.getString(R.string.lib_no_tracks))
            return
        }
        player.play(tracks.map { it.toPlayer(page) }, start.coerceIn(0, tracks.lastIndex))
    }

    /** Play or pause what the player has loaded (the release page's Play/Pause while its release is loaded). */
    fun toggle() = player.toggle()

    /** Puts [tracks] after the one playing ([next]) or at the end of the queue. */
    fun queue(tracks: List<TrackRow>, next: Boolean, page: ReleasePage? = null) {
        if (tracks.isEmpty()) {
            say(context.getString(R.string.lib_no_tracks))
            return
        }
        val list = tracks.map { it.toPlayer(page) }
        if (next) player.playNext(list) else player.addToQueue(list)
    }

    /** Plays a release from its first track, or from [pcmId]. */
    fun playRelease(id: String, pcmId: String? = null) = withRelease(id) { p ->
        val list = p.allTracks
        play(list, list.indexOfFirst { it.pcmId == pcmId }.coerceAtLeast(0), p)
    }

    /** A release's tracks after the one playing ([next]) or at the end of the queue. */
    fun queueRelease(id: String, next: Boolean) = withRelease(id) { p -> queue(p.allTracks, next, p) }

    private fun withRelease(id: String, then: (ReleasePage) -> Unit) {
        scope.launch {
            when (val r = api.get<ReleasePage>("/api/release/" + releasePath(id))) {
                is ApiResult.Failure -> say(r.message)
                is ApiResult.Ok -> then(r.value)
            }
        }
    }

    fun download(releaseId: String) = nav.navigate(Route.DownloadPage(releaseId))

    fun downloadTracks(tracks: List<TrackRow>) = LibDownloads.openTracks(nav, tracks)

    /** Sign… a release here no one signed: its review (ui-dl). */
    fun sign(path: String, title: String) = review(JsonObject(mapOf("path" to JsonPrimitive(path))), title)

    /** Edit… a record of yours: a review of a replacement record (ui-dl). */
    fun edit(record: String, title: String) = review(JsonObject(mapOf("record" to JsonPrimitive(record))), title)

    private fun review(body: JsonObject, title: String) {
        scope.launch {
            when (val r = api.post<ImportAnswer, JsonObject>("/api/import", body)) {
                is ApiResult.Ok -> {
                    val id = (r.value.id as? JsonPrimitive)?.contentOrNull ?: r.value.id?.jsonPrimitive?.contentOrNull
                    if (id != null) nav.navigate(Route.Review(id))
                }
                is ApiResult.Failure -> say(context.getString(R.string.lib_could_not_open, title) + ": " + r.message)
            }
        }
    }

    /** Copies [text]; Android 13 and later say so themselves. */
    fun copy(label: String, text: String) {
        val cm = context.getSystemService(ClipboardManager::class.java) ?: return
        cm.setPrimaryClip(ClipData.newPlainText(label, text))
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) say(context.getString(R.string.lib_copied))
    }
}

/** A release id as `GET /api/release/` takes it: the id escaped, `?record=` kept. */
fun releasePath(id: String): String {
    val i = id.indexOf("?record=")
    return if (i < 0) enc(id) else enc(id.substring(0, i)) + "?record=" + enc(id.substring(i + 8))
}

@Composable
fun rememberLibActions(nav: Navigator, snackbar: SnackbarHostState, fromList: Boolean = false): LibActions {
    val services = LocalAppServices.current
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    return remember(nav, snackbar, scope, context, fromList) {
        LibActions(nav, services.api, services.player, scope, snackbar, context, fromList)
    }
}

/**
 * While the screen is on: reads the node's status every 5 s and calls [onChange] when the library may have changed
 * (the catalog moved, or an action here changed it).
 */
@Composable
fun WatchLibrary(onChange: suspend () -> Unit) {
    val services = LocalAppServices.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val latest by rememberUpdatedState(onChange)
    LaunchedEffect(Unit) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            launch {
                while (true) {
                    LibState.poll(services.api)
                    delay(5_000)
                }
            }
            launch {
                merge(
                    LibState.status.map { it.catalog }.filterNotNull().distinctUntilChanged().drop(1).map { },
                    LibState.changed.drop(1).map { },
                ).collect { latest() }
            }
        }
    }
}
