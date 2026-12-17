package io.github.defvs.sazanami.downloads

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlin.math.floor
import kotlin.math.roundToLong

/**
 * Numbers as the desktop writes them (crates/szn-app/qml/Fmt.qml): decimal sizes, speeds, ETAs, lengths, stamps.
 * Units are symbols, the same in every language; words live in the string resources.
 */
object DlFormat {
    private val units = listOf("kB", "MB", "GB", "TB", "PB")

    /** "999 B", "1.23 MB", "12.3 MB", "123 MB"; "" for none. */
    fun size(n: Long?): String {
        if (n == null) return ""
        if (n < 1000) return "$n B"
        var x = n.toDouble()
        var i = -1
        do {
            x /= 1000
            i++
        } while (x >= 1000 && i < units.size - 1)
        val text = when {
            x >= 100 -> "%.0f".format(java.util.Locale.ROOT, x)
            x >= 10 -> "%.1f".format(java.util.Locale.ROOT, x)
            else -> "%.2f".format(java.util.Locale.ROOT, x)
        }
        return "$text ${units[i]}"
    }

    /** "1.23 MB/s"; "" when nothing moves. */
    fun speed(rate: Double): String = if (rate < 1) "" else size(rate.roundToLong()) + "/s"

    /** "12.3 %". */
    fun percent(fraction: Double): String = "%.1f %%".format(java.util.Locale.ROOT, fraction * 100)

    /** "∞" when unknown, else "45 s", "2 min 6 s", "1 h 12 min", "2 d 3 h". */
    fun eta(secs: Double?): String {
        if (secs == null || !secs.isFinite() || secs <= 0) return "∞"
        val s = secs.roundToLong()
        return when {
            s < 60 -> "$s s"
            s < 3600 -> "${s / 60} min ${s % 60} s"
            s < 86400 -> "${s / 3600} h ${(s % 3600) / 60} min"
            else -> "${s / 86400} d ${(s % 86400) / 3600} h"
        }
    }

    /** "3:07", "1:02:03". */
    fun length(secs: Double?): String {
        if (secs == null) return ""
        val t = secs.roundToLong()
        val h = t / 3600
        val m = (t % 3600) / 60
        val s = t % 60
        return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
    }

    /** "48 min", "1 h 12 min". */
    fun total(secs: Double): String {
        val m = (secs / 60).roundToLong()
        return if (m < 60) "$m min" else "${m / 60} h ${m % 60} min"
    }

    private val stampFormat = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")
    private val dayFormat = DateTimeFormatter.ofPattern("yyyy-MM-dd")

    /** "2026-12-16 14:05" in local time; "" for none. */
    fun stamp(ms: Long?, zone: ZoneId = ZoneId.systemDefault()): String =
        if (ms == null || ms <= 0) "" else stampFormat.format(Instant.ofEpochMilli(ms).atZone(zone))

    /** "2026-12-16" in local time. */
    fun day(ms: Long?, zone: ZoneId = ZoneId.systemDefault()): String =
        if (ms == null || ms <= 0) "" else dayFormat.format(Instant.ofEpochMilli(ms).atZone(zone))

    /** "12,345". */
    fun count(n: Long): String = "%,d".format(java.util.Locale.ROOT, n)

    /** "1 MiB" when a whole number of MiB, else a size. */
    fun pieceSize(bytes: Long): String {
        val mib = 1L shl 20
        return if (bytes > 0 && bytes % mib == 0L) "${bytes / mib} MiB" else size(bytes)
    }

    /** "16/44.1" from bits and a rate in Hz. */
    fun format(bits: Int?, rate: Int?): String {
        if (bits == null || rate == null || bits == 0 || rate == 0) return ""
        val k = floor(rate / 100.0 + 0.5) / 10
        val text = if (k == floor(k)) k.toLong().toString() else k.toString()
        return "$bits/$text"
    }

    /** "1" or, on a release of several discs, "2-07". */
    fun trackNo(disc: Int, n: Int, discs: Int): String = if (discs > 1) "%d-%02d".format(disc, n) else n.toString()

    /** The folder of files below the top folder all share ("A/x", "A/y" → "x", "y"), as the Files tab shows them. */
    fun stripTop(paths: List<String>): List<String> {
        if (paths.size < 2 && paths.firstOrNull()?.contains('/') != true) return paths
        val tops = paths.map { it.substringBefore('/', "") }
        val top = tops.firstOrNull().orEmpty()
        if (top.isEmpty() || tops.any { it != top }) return paths
        return paths.map { it.removePrefix("$top/") }
    }

    /** A path as the user knows it: `Music/Sazanami` for shared storage, else the path. */
    fun place(path: String?): String {
        if (path.isNullOrBlank()) return ""
        val shared = "/storage/emulated/0/"
        return when {
            path.startsWith(shared) -> path.removePrefix(shared)
            path == shared.trimEnd('/') -> ""
            else -> path
        }
    }
}
