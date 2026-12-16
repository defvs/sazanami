package io.github.defvs.sazanami.settings

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.util.Locale

class SettingsLogicTest {
    @Test
    fun sizesAreDecimal() {
        assertEquals("999 B", Fmt.size(999))
        assertEquals("1.00 kB", Fmt.size(1000))
        assertEquals("12.3 MB", Fmt.size(12_345_678))
        assertEquals("500 GB", Fmt.size(500_000_000_000))
        assertEquals("", Fmt.size(null))
    }

    @Test
    fun namesFallBackToTheFingerprintThenTheKey() {
        assertEquals("abcd efgh ijkl mnop", Fmt.groups("abcdefghijklmnop"))
        assertEquals("Ann", Fmt.userName("Ann", "abcdefghijklmnopqrst", "szn1xyz"))
        assertEquals("abcd efgh ijkl mnop", Fmt.userName(" ", "abcdefghijklmnopqrst", "szn1xyz"))
        assertEquals("szn1xyz", Fmt.userName(null, null, "szn1xyz"))
        assertEquals("AB", Fmt.initials("ann bell", null))
        assertEquals("AN", Fmt.initials("ann", null))
        assertEquals("QW", Fmt.initials(null, "szn1qwerty"))
    }

    @Test
    fun quotasReadAsTheDesktopShowsThem() {
        assertEquals("120 MB of 500 MB", Quota(measure = "blob_bytes", used = 120_000_000, of = 500_000_000).text())
        Locale.setDefault(Locale.US)
        assertEquals(
            "40 of 1,000 entries a day · over the limit",
            Quota(level = "over", measure = "per_day", used = 40, of = 1000).text(),
        )
        assertEquals("3 of 10 entries · near the limit", Quota(level = "near", measure = "entries", used = 3, of = 10).text())
    }

    @Test
    fun settingValuesAsText() {
        assertEquals("", NodeSettings.textOf(null))
        assertEquals("", NodeSettings.textOf(JsonNull))
        assertEquals("a, b", NodeSettings.textOf(JsonArray(listOf(JsonPrimitive("a"), JsonPrimitive("b")))))
        assertEquals("127.0.0.1:7740", NodeSettings.textOf(JsonPrimitive("127.0.0.1:7740")))
        assertEquals("5", NodeSettings.format(5.2, 0))
        Locale.setDefault(Locale.US)
        assertEquals("1.5", NodeSettings.format(1.5, 1))
    }

    @Test
    fun treeDocumentIdsBecomePaths() {
        assertEquals("/storage/emulated/0/Music/Rips", treeDocPath("primary:Music/Rips", "/storage/emulated/0"))
        assertEquals("/storage/emulated/0", treeDocPath("primary:", "/storage/emulated/0/"))
        assertEquals("/storage/1A2B-3C4D/Music", treeDocPath("1A2B-3C4D:Music/", "/storage/emulated/0"))
        assertNull(treeDocPath("nocolon", "/storage/emulated/0"))
        assertNull(treeDocPath(":x", "/storage/emulated/0"))
    }

    @Test
    fun asQueryOnlyForAnotherIdentity() {
        assertEquals("", asQuery(null))
        assertEquals("", asQuery(""))
    }
}
