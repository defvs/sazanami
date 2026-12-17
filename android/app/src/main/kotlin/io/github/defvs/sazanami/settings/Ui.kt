package io.github.defvs.sazanami.settings

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItemColors
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import coil3.compose.AsyncImage
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiImage
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.nav.LocalCanPop
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.delay
import java.text.NumberFormat
import java.util.Calendar
import java.util.Locale

// Small pieces the ui-set screens share (setup, settings, groups).

/** A top bar with Back when the stack has somewhere to go back to. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SznTopBar(
    title: String,
    nav: Navigator,
    subtitle: String? = null,
    actions: @Composable RowScope.() -> Unit = {},
) {
    TopAppBar(
        title = {
            Column {
                Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (!subtitle.isNullOrEmpty()) {
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        navigationIcon = {
            if (LocalCanPop.current) {
                IconButton(onClick = { nav.back() }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                }
            }
        },
        actions = actions,
    )
}

/** A section's heading in a list. */
@Composable
fun SectionHeader(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 16.dp, top = 20.dp, bottom = 4.dp),
    )
}

/** The node's refusal or another error, in the error colour; nothing when [text] is empty. */
@Composable
fun ErrorLine(text: String?, modifier: Modifier = Modifier) {
    if (text.isNullOrEmpty()) return
    Text(
        text.replaceFirstChar { it.uppercase() },
        color = MaterialTheme.colorScheme.error,
        style = MaterialTheme.typography.bodyMedium,
        modifier = modifier,
    )
}

/** Muted text under a control. */
@Composable
fun NoteLine(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        style = MaterialTheme.typography.bodyMedium,
        modifier = modifier,
    )
}

/** A monospace line (keys, links, fingerprints). */
@Composable
fun MonoText(text: String, modifier: Modifier = Modifier, maxLines: Int = Int.MAX_VALUE) {
    Text(
        text,
        fontFamily = FontFamily.Monospace,
        style = MaterialTheme.typography.bodyMedium,
        maxLines = maxLines,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier,
    )
}

/**
 * A user's picture (an image hash of the node), or their initials in a circle. [selected] swaps the
 * circle to primary colours so it stays visible on a selected (secondaryContainer) row.
 */
@Composable
fun Avatar(hash: String?, name: String, key: String = "", size: Dp = 40.dp, selected: Boolean = false) {
    val shape = CircleShape
    if (!hash.isNullOrEmpty()) {
        AsyncImage(
            model = ApiImage(hash),
            contentDescription = null,
            contentScale = ContentScale.Crop,
            modifier = Modifier
                .size(size)
                .clip(shape)
                .background(MaterialTheme.colorScheme.surfaceContainerHighest),
        )
    } else {
        Box(
            Modifier
                .size(size)
                .clip(shape)
                .background(if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.secondaryContainer),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                Fmt.initials(name, key),
                color = if (selected) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSecondaryContainer,
                style = if (size < 36.dp) MaterialTheme.typography.labelSmall else MaterialTheme.typography.labelLarge,
            )
        }
    }
}

/** A question with Cancel and its action ([confirm]). */
@Composable
fun ConfirmDialog(
    title: String,
    confirm: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    detail: String? = null,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = detail?.let { { Text(it) } },
        confirmButton = {
            TextButton(onClick = {
                onDismiss()
                onConfirm()
            }) { Text(confirm) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.set_cancel)) } },
    )
}

/** Buttons in a row, at the end. */
@Composable
fun ButtonRow(modifier: Modifier = Modifier, content: @Composable RowScope.() -> Unit) {
    Row(
        modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/**
 * A value read from the node while the screen is shown, again every [everyMs] (0: once) and on [Polled.reload].
 * The last good value stays while a later read fails.
 */
@Stable
class Polled<T> internal constructor() {
    var value: T? by mutableStateOf(null)
        internal set
    var failure: ApiResult.Failure? by mutableStateOf(null)
        internal set
    internal var ask by mutableIntStateOf(0)

    /** Reads it again now. */
    fun reload() {
        ask++
    }
}

@Composable
fun <T> rememberPolled(vararg keys: Any?, everyMs: Long = 0, load: suspend () -> ApiResult<T>): Polled<T> {
    val p = remember(*keys) { Polled<T>() }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(p, p.ask, owner) {
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                when (val r = load()) {
                    is ApiResult.Ok -> {
                        p.value = r.value
                        p.failure = null
                    }
                    is ApiResult.Failure -> p.failure = r
                }
                if (everyMs <= 0) break
                delay(everyMs)
            }
        }
    }
    return p
}

/** A one-shot state for a dialog or a sheet: the thing it is about, or null when closed. */
@Composable
fun <T> rememberOpen(): MutableState<T?> = remember { mutableStateOf(null) }

/** Hands [text] to the share sheet. */
fun shareText(context: Context, text: String, title: String? = null) {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_TEXT, text)
        if (title != null) putExtra(Intent.EXTRA_TITLE, title)
    }
    context.startActivity(Intent.createChooser(send, title))
}

/** Puts [text] on the clipboard (Android 13+ shows its own confirmation). */
fun copyText(context: Context, label: String, text: String) {
    val cm = context.getSystemService(ClipboardManager::class.java) ?: return
    cm.setPrimaryClip(ClipData.newPlainText(label, text))
}

/** Formatting as the desktop app does it (`Fmt.qml`). */
object Fmt {
    /** A decimal size: "12.3 MB". */
    fun size(n: Long?): String {
        if (n == null) return ""
        if (n < 1000) return "$n B"
        val u = listOf("kB", "MB", "GB", "TB", "PB")
        var v = n.toDouble()
        var i = -1
        do {
            v /= 1000
            i++
        } while (v >= 1000 && i < u.size - 1)
        val digits = if (v >= 100) 0 else if (v >= 10) 1 else 2
        return String.format(Locale.ROOT, "%.${digits}f", v) + " " + u[i]
    }

    /** "12,345" (the user's locale's grouping). */
    fun count(n: Long): String = NumberFormat.getIntegerInstance().format(n)

    private fun two(n: Int) = if (n < 10) "0$n" else "$n"

    /** "2024-03-09" (local time). */
    fun day(ms: Long?): String {
        if (ms == null || ms <= 0) return ""
        val c = Calendar.getInstance().apply { timeInMillis = ms }
        return "${c.get(Calendar.YEAR)}-${two(c.get(Calendar.MONTH) + 1)}-${two(c.get(Calendar.DAY_OF_MONTH))}"
    }

    /** "2024-03-09 14:05". */
    fun stamp(ms: Long?): String {
        if (ms == null || ms <= 0) return ""
        val c = Calendar.getInstance().apply { timeInMillis = ms }
        return day(ms) + " " + two(c.get(Calendar.HOUR_OF_DAY)) + ":" + two(c.get(Calendar.MINUTE))
    }

    /** A fingerprint in groups of four. */
    fun groups(fp: String?): String = (fp ?: "").chunked(4).joinToString(" ")

    /** A user's name; without one, the start of their fingerprint, else of their key. */
    fun userName(name: String?, fp: String?, key: String?): String = name?.takeIf { it.isNotBlank() }
        ?: groups((fp ?: "").take(16)).takeIf { it.isNotEmpty() }
        ?: (key ?: "").take(16)

    /** Two letters for a circle without a picture: from the name, else from the key (after its `szn1`). */
    fun initials(name: String?, key: String?): String {
        val n = (name ?: "").trim()
        if (n.isNotEmpty()) {
            val parts = n.split(Regex("[\\s_\\-.]+")).filter { it.isNotEmpty() }
            if (parts.size > 1) return (firstChar(parts[0]) + firstChar(parts[1])).uppercase()
            return n.codePoints().limit(2).toArray().joinToString("") { String(Character.toChars(it)) }.uppercase()
        }
        return (key ?: "").drop(4).take(2).uppercase()
    }

    private fun firstChar(s: String): String = String(Character.toChars(s.codePointAt(0)))
}

/**
 * A folder's path as shown: under the phone's shared storage, the path from there (`Music/Sazanami`, as the Files
 * app shows it); a folder in the app's own storage by name, since its path means nothing to the user.
 */
@Composable
fun shownPath(path: String): String {
    val context = LocalContext.current
    val own = remember(context) {
        // The data folder by both of its names (`/data/user/0/<package>` links to `/data/data/<package>`).
        listOf(context.dataDir.absolutePath, context.dataDir.canonicalPath).distinct()
    }
    val shared = remember { android.os.Environment.getExternalStorageDirectory().absolutePath.trimEnd('/') + "/" }
    val inApp = stringResource(R.string.set_in_app_storage)
    return when {
        own.any { path == it || path.startsWith("$it/") } -> inApp
        path.startsWith(shared) && path.length > shared.length -> path.removePrefix(shared)
        else -> path
    }
}

/** A row's colours in a sheet or dialog: no fill of its own, so it sits on the sheet's colour; greyed when off. */
@Composable
fun sheetItemColors(enabled: Boolean = true): ListItemColors {
    val off = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.38f)
    return if (enabled) {
        ListItemDefaults.colors(containerColor = Color.Transparent)
    } else {
        ListItemDefaults.colors(
            containerColor = Color.Transparent,
            headlineColor = off,
            leadingIconColor = off,
        )
    }
}
