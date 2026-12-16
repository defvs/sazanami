package io.github.defvs.sazanami.library

import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import io.github.defvs.sazanami.R
import java.text.NumberFormat
import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import kotlin.math.floor
import kotlin.math.roundToLong

/** Numbers, sizes, lengths and dates as the desktop app writes them (its `Fmt`), without words to translate. */
object LibFmt {
    /** Decimal sizes, as the node writes them: "999 B", "1.23 MB", "12.3 GB", "123 GB". */
    fun size(bytes: Long, locale: Locale = Locale.getDefault()): String {
        if (bytes < 1000) return "$bytes B"
        val units = listOf("kB", "MB", "GB", "TB", "PB")
        var n = bytes.toDouble()
        var i = -1
        do {
            n /= 1000
            i++
        } while (n >= 1000 && i < units.size - 1)
        val digits = if (n >= 100) 0 else if (n >= 10) 1 else 2
        return String.format(locale, "%.${digits}f", n) + " " + units[i]
    }

    /** "1.23 MB/s"; "" when nothing moves. */
    fun speed(bytesPerSec: Double, locale: Locale = Locale.getDefault()): String =
        if (bytesPerSec < 1) "" else size(bytesPerSec.roundToLong(), locale) + "/s"

    /** "3:07", "1:02:03". */
    fun length(secs: Double): String {
        val s = secs.roundToLong().coerceAtLeast(0)
        val h = s / 3600
        val m = (s % 3600) / 60
        val ss = s % 60
        return if (h > 0) "%d:%02d:%02d".format(Locale.ROOT, h, m, ss) else "%d:%02d".format(Locale.ROOT, m, ss)
    }

    /** "1 h 12 min", "48 min". */
    fun total(secs: Double): String {
        val m = (secs / 60).roundToLong().coerceAtLeast(0)
        return if (m < 60) "$m min" else "${m / 60} h ${m % 60} min"
    }

    /** "2024-03-09" in the device's time zone; "" for none. */
    fun day(ms: Long?, zone: ZoneId = ZoneId.systemDefault()): String {
        if (ms == null || ms <= 0) return ""
        val d = Instant.ofEpochMilli(ms).atZone(zone).toLocalDate()
        return "%04d-%02d-%02d".format(Locale.ROOT, d.year, d.monthValue, d.dayOfMonth)
    }

    /** "16/44.1" from bits and a rate in Hz; "" without both. */
    fun format(bits: Int?, rate: Int?): String {
        if (bits == null || rate == null || bits <= 0 || rate <= 0) return ""
        val k = Math.round(rate / 100.0) / 10.0
        val text = if (k == floor(k)) k.toLong().toString() else k.toString()
        return "$bits/$text"
    }

    /** "12,345" (grouped as the device's language groups). */
    fun count(n: Long, locale: Locale = Locale.getDefault()): String = NumberFormat.getIntegerInstance(locale).format(n)

    /** "42.0 %" of a part (0 to 1), never past the end. */
    fun percent(part: Double, locale: Locale = Locale.getDefault()): String =
        String.format(locale, "%.1f %%", floor(part.coerceIn(0.0, 1.0) * 1000) / 10)

    /** Two letters for a circle without a picture: from the name, else from the key (after its `szn1`). */
    fun initials(name: String?, key: String?): String {
        val n = name?.trim().orEmpty()
        if (n.isNotEmpty()) {
            val parts = n.split(Regex("[\\s_\\-.]+")).filter { it.isNotEmpty() }
            return if (parts.size > 1) {
                (firstChar(parts[0]) + firstChar(parts[1])).uppercase()
            } else {
                n.codePoints().limit(2).toArray().joinToString("") { String(Character.toChars(it)) }.uppercase()
            }
        }
        return key.orEmpty().drop(4).take(2).uppercase()
    }

    private fun firstChar(s: String): String = String(Character.toChars(s.codePointAt(0)))

    /** A fingerprint in groups of four, as `szn` prints it. */
    fun fpGroups(fp: String?): String = fp.orEmpty().chunked(4).joinToString(" ")

    /** A user's name; without one, the start of their fingerprint (grouped), else of their key. */
    fun userName(u: UserRow?): String {
        if (u == null) return ""
        u.name?.takeIf { it.isNotBlank() }?.let { return it }
        val fp = fpGroups(u.fp.orEmpty().take(16))
        return fp.ifEmpty { u.key.take(16) }
    }

    /** Whether a user is shown by fingerprint (no name): in a monospace face. */
    fun unnamed(u: UserRow?): Boolean = u != null && u.name.isNullOrBlank()

    /** A library folder path without its trailing separators. */
    fun path(p: String): String = p.trimEnd('/', '\\').ifEmpty { p }

    /** The last part of a path ("Music" for "/storage/emulated/0/Music"). */
    fun folderName(p: String): String = path(p).substringAfterLast('/').substringAfterLast('\\').ifEmpty { p }

    /**
     * A credit as parts: (text, artist name or null), the joiners kept, for a line of links. [names] are the artists
     * the node found in it (the row's `credits`); a name not found as written is left out of the links, and when none
     * is, the credit is one part.
     */
    fun creditParts(credit: String, names: List<String>): List<Pair<String, String?>> {
        val out = mutableListOf<Pair<String, String?>>()
        var at = 0
        for (name in names) {
            val i = credit.indexOf(name, at, ignoreCase = true)
            if (i < 0) continue
            if (i > at) out += credit.substring(at, i) to null
            out += credit.substring(i, i + name.length) to name
            at = i + name.length
        }
        if (at < credit.length) out += credit.substring(at) to null
        return out.ifEmpty { listOf(credit to null) }
    }
}

// ---- Words ------------------------------------------------------------------------------------------------------

/** "CD", "Digital", …; a kind the app does not know as it is. */
@Composable
@ReadOnlyComposable
fun kindWord(kind: String?): String = when (kind) {
    "cd" -> stringResource(R.string.lib_kind_cd)
    "digital" -> stringResource(R.string.lib_kind_digital)
    "vinyl" -> stringResource(R.string.lib_kind_vinyl)
    "cassette" -> stringResource(R.string.lib_kind_cassette)
    "other" -> stringResource(R.string.lib_kind_other)
    else -> kind.orEmpty()
}

/** A file's role: "Log", "Cue", … */
@Composable
@ReadOnlyComposable
fun roleWord(role: String): String = when (role) {
    "log" -> stringResource(R.string.lib_role_log)
    "cue" -> stringResource(R.string.lib_role_cue)
    "playlist" -> stringResource(R.string.lib_role_playlist)
    "cover" -> stringResource(R.string.lib_role_cover)
    "scan" -> stringResource(R.string.lib_role_scan)
    "booklet" -> stringResource(R.string.lib_role_booklet)
    "other" -> stringResource(R.string.lib_role_other)
    "audio" -> stringResource(R.string.lib_role_audio)
    "tags" -> stringResource(R.string.lib_role_tags)
    "thumb" -> stringResource(R.string.lib_role_thumb)
    else -> role
}

/** What a release mark means: "On the network", "Signed by you", …; "" for none. */
@Composable
@ReadOnlyComposable
fun classWord(cls: String): String = when (cls) {
    "net" -> stringResource(R.string.lib_class_net)
    "local" -> stringResource(R.string.lib_class_local)
    "shared" -> stringResource(R.string.lib_class_shared)
    "unshared" -> stringResource(R.string.lib_class_unshared)
    "own" -> stringResource(R.string.lib_class_own)
    "trusted" -> stringResource(R.string.lib_class_trusted)
    else -> ""
}

/** "2 discs, 23 tracks, 1 h 12 min". */
@Composable
fun trackFacts(discs: Int, tracks: Int, seconds: Double): String {
    val parts = mutableListOf<String>()
    if (discs > 1) parts += pluralStringResource(R.plurals.lib_discs, discs, discs)
    var t = pluralStringResource(R.plurals.lib_tracks, tracks, LibFmt.count(tracks.toLong()))
    if (seconds > 0) t += ", " + LibFmt.total(seconds)
    parts += t
    return parts.joinToString(", ")
}

/** How this node knows a user (a user row's class): "You", "Followed", "Member of …", … */
@Composable
fun userClassWord(u: UserRow, mainKey: String): String = when (u.cls) {
    "own" -> if (u.key == mainKey) stringResource(R.string.lib_user_you) else stringResource(R.string.lib_user_identity)
    "followed" -> stringResource(R.string.lib_user_followed)
    "trusted" -> stringResource(R.string.lib_user_trusted)
    "blocked" -> stringResource(R.string.lib_user_blocked)
    else -> {
        val names = u.groups.mapNotNull { it.name?.takeIf { n -> n.isNotBlank() } }
        if (names.isNotEmpty()) stringResource(R.string.lib_member_of, names.joinToString(", "))
        else stringResource(R.string.lib_user_not_followed)
    }
}

/** "12 releases", "Appears on 3 releases". */
@Composable
fun artistFacts(a: ArtistRow): String =
    if (a.releases > 0) pluralStringResource(R.plurals.lib_releases, a.releases, LibFmt.count(a.releases.toLong()))
    else pluralStringResource(R.plurals.lib_appears_on, a.appears, LibFmt.count(a.appears.toLong()))

/** Why a running download fetches nothing; "" when it fetches. */
@Composable
fun waitingWord(j: Job): String {
    val group = j.group != null
    return when (j.waiting) {
        "no_peers" -> stringResource(if (group) R.string.lib_wait_no_member else R.string.lib_wait_no_peers)
        "not_held" -> stringResource(if (group) R.string.lib_wait_member_rest else R.string.lib_wait_peer_rest)
        "busy" -> stringResource(R.string.lib_wait_busy)
        "not_answering" -> stringResource(R.string.lib_wait_not_answering)
        else -> ""
    }
}

/** What a feed takes of its limit: "120 MB of 500 MB", "40 of 100 entries a day". */
@Composable
fun quotaWord(q: Quota): String = when (q.measure) {
    "per_day" -> stringResource(R.string.lib_quota_per_day, LibFmt.count(q.used), LibFmt.count(q.of))
    "entries" -> stringResource(R.string.lib_quota_entries, LibFmt.count(q.used), LibFmt.count(q.of))
    else -> stringResource(R.string.lib_quota_bytes, LibFmt.size(q.used), LibFmt.size(q.of))
}

/** A note kind's word. */
@Composable
@ReadOnlyComposable
fun noteKindWord(kind: String): String = when (kind) {
    "comment" -> stringResource(R.string.lib_note_comment)
    "metadata" -> stringResource(R.string.lib_note_metadata)
    "bad_rip" -> stringResource(R.string.lib_note_bad_rip)
    "preferred" -> stringResource(R.string.lib_note_preferred)
    "same_release" -> stringResource(R.string.lib_note_same_release)
    else -> kind
}

/** The fields a metadata note sets (Vorbis comment names), with their words. */
val NOTE_FIELDS: List<Pair<String, Int>> = listOf(
    "TITLE" to R.string.lib_field_title,
    "ARTIST" to R.string.lib_field_artist,
    "DATE" to R.string.lib_field_date,
    "LABEL" to R.string.lib_field_label,
    "CATALOGNUMBER" to R.string.lib_field_catalog,
    "ALBUM" to R.string.lib_field_album,
    "GENRE" to R.string.lib_field_genre,
)

/** A field's word ("Title"); a field the app does not know as it is. */
@Composable
@ReadOnlyComposable
fun fieldWord(field: String): String =
    NOTE_FIELDS.firstOrNull { it.first.equals(field, ignoreCase = true) }?.let { stringResource(it.second) } ?: field
