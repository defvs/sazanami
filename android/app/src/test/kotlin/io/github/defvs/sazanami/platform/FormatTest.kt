package io.github.defvs.sazanami.platform

import org.junit.Assert.assertEquals
import org.junit.Test

class FormatTest {
    @Test
    fun bytes() {
        assertEquals("0 B", Format.bytes(0))
        assertEquals("999 B", Format.bytes(999))
        assertEquals("9.80 kB", Format.bytes(9_800))
        assertEquals("310 kB", Format.bytes(310_000))
        assertEquals("1.23 MB", Format.bytes(1_234_567))
        assertEquals("196 MB", Format.bytes(196_000_000))
        assertEquals("1.00 MB", Format.bytes(999_999))
        assertEquals("12.3 GB", Format.bytes(12_300_000_000))
    }

    @Test
    fun rates() {
        assertEquals("1.23 MB/s", Format.rate(1_230_000))
        assertEquals("310 kB/s", Format.rate(310_000))
    }

    @Test
    fun percent() {
        assertEquals("42.0 %", Format.percent(42, 100))
        assertEquals("63.5 %", Format.percent(635, 1000))
        assertEquals("0.0 %", Format.percent(5, 0))
    }

    @Test
    fun durations() {
        assertEquals("45 s", Format.duration(45))
        assertEquals("2 min 6 s", Format.duration(126))
        assertEquals("3 min", Format.duration(180))
        assertEquals("1 h 5 min", Format.duration(3_900))
        assertEquals("2 h", Format.duration(7_200))
        assertEquals("2 d 3 h", Format.duration(2 * 86_400 + 3 * 3_600))
    }
}
