package io.github.defvs.sazanami.platform

import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToLong

/** Sizes, rates and durations as the desktop app writes them ("1.23 MB/s", "196 MB", "2 min 6 s"). */
internal object Format {
    /** Bytes in SI units with three significant digits: 980 B, 9.80 kB, 310 kB, 1.23 MB. */
    fun bytes(n: Long): String {
        if (abs(n) < 1000) return "$n B"
        val units = arrayOf("kB", "MB", "GB", "TB", "PB")
        var v = n / 1000.0
        var i = 0
        while (abs(v) >= 999.5 && i < units.lastIndex) {
            v /= 1000.0
            i++
        }
        val digits = when {
            abs(v) >= 99.95 -> 0
            abs(v) >= 9.995 -> 1
            else -> 2
        }
        return String.format(Locale.ROOT, "%.${digits}f %s", v, units[i])
    }

    /** Bytes per second: "1.23 MB/s". */
    fun rate(bytesPerSec: Long): String = bytes(bytesPerSec) + "/s"

    /** A percentage with one decimal: "42.0 %". */
    fun percent(done: Long, total: Long): String =
        String.format(Locale.ROOT, "%.1f %%", if (total > 0) done * 100.0 / total else 0.0)

    /** A duration in at most two units: "45 s", "2 min 6 s", "1 h 5 min", "2 d 3 h". */
    fun duration(secs: Long): String {
        val s = secs.coerceAtLeast(0)
        return when {
            s < 60 -> "$s s"
            s < 3600 -> if (s % 60 == 0L) "${s / 60} min" else "${s / 60} min ${s % 60} s"
            s < 86400 -> {
                val m = ((s % 3600) / 60.0).roundToLong().coerceAtMost(59)
                if (m == 0L) "${s / 3600} h" else "${s / 3600} h $m min"
            }
            else -> {
                val h = (s % 86400) / 3600
                if (h == 0L) "${s / 86400} d" else "${s / 86400} d $h h"
            }
        }
    }
}
