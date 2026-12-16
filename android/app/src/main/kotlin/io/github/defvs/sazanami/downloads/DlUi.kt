package io.github.defvs.sazanami.downloads

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.provider.DocumentsContract
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import coil3.compose.AsyncImage
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiImage
import kotlinx.coroutines.delay

/** Runs [block] every [everyMs] while the screen is started (on screen, app in front); restarts when [key] changes. */
@Composable
fun PollWhileStarted(key: Any?, everyMs: Long, block: suspend () -> Unit) {
    val owner = LocalLifecycleOwner.current
    val current by rememberUpdatedState(block)
    LaunchedEffect(owner, key) {
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                current()
                delay(everyMs)
            }
        }
    }
}

/**
 * A release's cover from its thumbnail blob, over its first letter or digit on a tinted square (shown without a blob,
 * while it loads, or when the node cannot send it).
 */
@Composable
fun Cover(thumb: String?, title: String, size: Dp, modifier: Modifier = Modifier) {
    Box(
        modifier
            .size(size)
            .clip(RoundedCornerShape(4.dp))
            .background(MaterialTheme.colorScheme.secondaryContainer),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            title.firstOrNull { it.isLetterOrDigit() }?.uppercase() ?: "",
            style = if (size >= 64.dp) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.titleMedium,
            color = MaterialTheme.colorScheme.onSecondaryContainer,
        )
        if (!thumb.isNullOrBlank()) {
            AsyncImage(
                model = ApiImage(thumb),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize(),
            )
        }
    }
}

/** One fact of a details list: a label and its value; [onClick] makes the value a link. */
data class Fact(val label: String, val value: String, val tone: Tone = Tone.Normal, val onClick: (() -> Unit)? = null) {
    enum class Tone { Normal, Error, Warning }
}

/** Facts as two columns, label then value, as the desktop's General tab and review facts. */
@Composable
fun Facts(facts: List<Fact>, modifier: Modifier = Modifier, labelWidth: Dp = 120.dp) {
    androidx.compose.foundation.layout.Column(modifier) {
        facts.forEach { f ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)) {
                Text(
                    f.label,
                    modifier = Modifier.width(labelWidth),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val color = when (f.tone) {
                    Fact.Tone.Error -> MaterialTheme.colorScheme.error
                    Fact.Tone.Warning -> MaterialTheme.colorScheme.tertiary
                    Fact.Tone.Normal -> if (f.onClick != null) MaterialTheme.colorScheme.primary else Color.Unspecified
                }
                val click = f.onClick
                Text(
                    f.value,
                    modifier = Modifier.weight(1f).let { if (click != null) it.clickable(onClick = click) else it },
                    style = MaterialTheme.typography.bodyMedium,
                    color = color,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** The word of a row's state: a running download says why it waits, when it does. */
@Composable
fun stateText(row: TransferRow): String {
    if (row.isUpload) {
        return stringResource(if (row.state == "uploading") R.string.dl_state_uploading else R.string.dl_state_idle)
    }
    return when (row.state) {
        "running" -> waitingText(row.job) ?: stringResource(R.string.dl_state_downloading)
        "orphaned" -> stringResource(R.string.dl_state_downloading)
        "rebuilding" -> stringResource(R.string.dl_state_rebuilding)
        "paused" -> stringResource(R.string.dl_state_paused)
        "done" -> stringResource(R.string.dl_state_done)
        "failed" -> stringResource(R.string.dl_state_failed)
        "cancelled" -> stringResource(R.string.dl_state_cancelled)
        else -> row.state
    }
}

/** Why a running download fetches nothing; null when it fetches. A group's download asks members. */
@Composable
fun waitingText(job: Job?): String? {
    val group = job?.group != null && job.group !is kotlinx.serialization.json.JsonNull
    return when (job?.waiting) {
        "no_peers" -> stringResource(if (group) R.string.dl_wait_no_member else R.string.dl_wait_no_peers)
        "not_held" -> stringResource(if (group) R.string.dl_wait_not_held_group else R.string.dl_wait_not_held)
        "busy" -> stringResource(R.string.dl_wait_busy)
        "not_answering" -> stringResource(R.string.dl_wait_not_answering)
        // Held on mobile data (the `wifi_only` setting): plat's words, as its notification says it.
        "metered" -> stringResource(R.string.plat_wait_metered)
        else -> null
    }
}

/** A row's name: the title, "(N tracks)" when only some were asked for; an orphaned download by its number. */
@Composable
fun rowName(row: TransferRow): String {
    val u = row.upload
    if (u != null) {
        val n = u.tracks ?: 0
        val tracks = pluralStringResource(R.plurals.dl_tracks, n, n)
        if (row.title.isBlank()) return tracks
        return if (u.what == "tracks") stringResource(R.string.dl_name_some, row.title, tracks) else row.title
    }
    val j = row.job ?: return ""
    if (row.isOrphan) return stringResource(R.string.dl_orphan, (j.download ?: 0).toString())
    return if (j.what == "tracks" && j.chosen.isNotEmpty()) {
        stringResource(
            R.string.dl_name_some,
            row.title,
            pluralStringResource(R.plurals.dl_tracks, j.chosen.size, j.chosen.size),
        )
    } else {
        row.title
    }
}

/** Which extras a download writes: Auto, All, None, or the kinds ("Logs, cues"). */
@Composable
fun extrasText(e: String?): String {
    val words = mapOf(
        "log" to stringResource(R.string.dl_extras_logs),
        "cue" to stringResource(R.string.dl_extras_cues),
        "playlist" to stringResource(R.string.dl_extras_playlists),
        "cover" to stringResource(R.string.dl_extras_covers),
        "scan" to stringResource(R.string.dl_extras_scans),
        "booklet" to stringResource(R.string.dl_extras_booklets),
        "other" to stringResource(R.string.dl_extras_others),
    )
    return when (e) {
        null, "", "auto" -> stringResource(R.string.dl_extras_auto)
        "none" -> stringResource(R.string.dl_extras_none)
        "all" -> stringResource(R.string.dl_extras_all)
        else -> e.split(",").map { it.trim() }.filter { it.isNotEmpty() }
            .joinToString(", ") { words[it] ?: it }
            .replaceFirstChar { it.uppercase() }
    }
}

/** The word of a file role. */
@Composable
fun roleText(role: String): String = when (role) {
    "log" -> stringResource(R.string.dl_role_log)
    "cue" -> stringResource(R.string.dl_role_cue)
    "playlist" -> stringResource(R.string.dl_role_playlist)
    "cover" -> stringResource(R.string.dl_role_cover)
    "scan" -> stringResource(R.string.dl_role_scan)
    "booklet" -> stringResource(R.string.dl_role_booklet)
    "other" -> stringResource(R.string.dl_role_other)
    "audio" -> stringResource(R.string.dl_role_audio)
    "tags" -> stringResource(R.string.dl_role_tags)
    "thumb" -> stringResource(R.string.dl_role_thumb)
    else -> role
}

/** The word of a release kind. */
@Composable
fun kindText(kind: String?): String = when (kind) {
    "cd" -> stringResource(R.string.dl_kind_cd)
    "digital" -> stringResource(R.string.dl_kind_digital)
    "vinyl" -> stringResource(R.string.dl_kind_vinyl)
    "cassette" -> stringResource(R.string.dl_kind_cassette)
    "other" -> stringResource(R.string.dl_kind_other)
    else -> kind.orEmpty()
}

/**
 * Opens a folder of shared storage in the system's file manager; false when it is not in shared storage or
 * nothing opens it.
 */
fun openFolder(context: Context, path: String): Boolean {
    if (!path.startsWith(DlStorage.PRIMARY)) return false
    val rel = path.removePrefix(DlStorage.PRIMARY).trim('/')
    val uri = DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:$rel")
    val intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, DocumentsContract.Document.MIME_TYPE_DIR)
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    return try {
        context.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}
