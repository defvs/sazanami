package io.github.defvs.sazanami.downloads

import org.junit.Assert.assertEquals
import org.junit.Test
import java.time.ZoneOffset

class DlFormatTest {
    @Test
    fun sizesAreDecimalWithThreeFigures() {
        assertEquals("", DlFormat.size(null))
        assertEquals("999 B", DlFormat.size(999))
        assertEquals("1.00 kB", DlFormat.size(1000))
        assertEquals("1.23 MB", DlFormat.size(1_234_000))
        assertEquals("12.3 MB", DlFormat.size(12_340_000))
        assertEquals("123 MB", DlFormat.size(123_400_000))
        assertEquals("1.50 GB", DlFormat.size(1_500_000_000))
    }

    @Test
    fun speedsAreSizesPerSecondAndNothingWhenStill() {
        assertEquals("", DlFormat.speed(0.0))
        assertEquals("", DlFormat.speed(0.5))
        assertEquals("1.23 MB/s", DlFormat.speed(1_234_000.4))
    }

    @Test
    fun etasLikeTheDesktop() {
        assertEquals("∞", DlFormat.eta(null))
        assertEquals("∞", DlFormat.eta(0.0))
        assertEquals("∞", DlFormat.eta(Double.POSITIVE_INFINITY))
        assertEquals("45 s", DlFormat.eta(45.0))
        assertEquals("2 min 6 s", DlFormat.eta(126.0))
        assertEquals("1 h 12 min", DlFormat.eta(4320.0))
        assertEquals("2 d 3 h", DlFormat.eta(2 * 86400.0 + 3 * 3600.0 + 59))
    }

    @Test
    fun lengthsAndTotals() {
        assertEquals("", DlFormat.length(null))
        assertEquals("3:07", DlFormat.length(187.0))
        assertEquals("1:02:03", DlFormat.length(3723.0))
        assertEquals("48 min", DlFormat.total(48 * 60.0))
        assertEquals("1 h 12 min", DlFormat.total(72 * 60.0))
    }

    @Test
    fun stampsInTheZoneGiven() {
        assertEquals("", DlFormat.stamp(null))
        assertEquals("", DlFormat.stamp(0))
        assertEquals("2026-12-16 14:05", DlFormat.stamp(1_797_429_900_000, ZoneOffset.UTC))
        assertEquals("2026-12-16", DlFormat.day(1_797_429_900_000, ZoneOffset.UTC))
    }

    @Test
    fun audioFormatsAndTrackNumbers() {
        assertEquals("16/44.1", DlFormat.format(16, 44100))
        assertEquals("24/96", DlFormat.format(24, 96000))
        assertEquals("", DlFormat.format(null, 44100))
        assertEquals("7", DlFormat.trackNo(1, 7, 1))
        assertEquals("2-07", DlFormat.trackNo(2, 7, 2))
    }

    @Test
    fun countsAndPieceSizes() {
        assertEquals("12,345", DlFormat.count(12345))
        assertEquals("1 MiB", DlFormat.pieceSize(1L shl 20))
        assertEquals("4 MiB", DlFormat.pieceSize(4L shl 20))
        assertEquals("1.50 MB", DlFormat.pieceSize(1_500_000))
    }

    @Test
    fun theTopFolderAllFilesShareIsDropped() {
        assertEquals(listOf("x.flac", "y.log"), DlFormat.stripTop(listOf("A/x.flac", "A/y.log")))
        assertEquals(listOf("A/x.flac", "B/y.log"), DlFormat.stripTop(listOf("A/x.flac", "B/y.log")))
        assertEquals(listOf("x.flac", "y.log"), DlFormat.stripTop(listOf("x.flac", "y.log")))
        assertEquals(listOf("x.flac"), DlFormat.stripTop(listOf("A/x.flac")))
    }

    @Test
    fun sharedStoragePlacesLoseTheirVolume() {
        assertEquals("Music/Sazanami", DlFormat.place("/storage/emulated/0/Music/Sazanami"))
        assertEquals("", DlFormat.place("/storage/emulated/0"))
        assertEquals("/storage/1234-5678/Music", DlFormat.place("/storage/1234-5678/Music"))
        assertEquals("", DlFormat.place(null))
    }
}
