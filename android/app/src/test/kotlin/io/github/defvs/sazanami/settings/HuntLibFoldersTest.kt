package io.github.defvs.sazanami.settings

import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * Bug hunt (apps, lib): the Folders pane's sharing of the download folder (APPS-11). Its public sharing is the
 * `download_dir_shared` setting, which the node applies to the folder at each start; its groups go through
 * `library/add` with its public sharing unchanged (as the desktop, qml/FoldersPane.qml).
 */
class HuntLibFoldersTest {
    private val dl = "/storage/emulated/0/Music/Sazanami"
    private val music = "/storage/emulated/0/Music/CDs"

    /** Each call as "METHOD path" and its body as JSON. */
    private fun recording(calls: MutableList<Pair<String, JsonElement?>>): SznApi {
        val t = ApiTransport { method, path, body, _ ->
            calls += "$method $path" to body?.let { Json.parseToJsonElement(it) }
            RawAnswer(200, mapOf("content-type" to "application/json"), "{}".encodeToByteArray())
        }
        return SznApi(t, io = Dispatchers.Unconfined)
    }

    private fun json(s: String) = Json.parseToJsonElement(s)

    private fun share(f: LibraryFolder, isDownloads: Boolean, shared: Boolean, groups: List<String>): List<Pair<String, JsonElement?>> {
        val calls = mutableListOf<Pair<String, JsonElement?>>()
        val r = runBlocking { shareFolder(recording(calls), f, isDownloads, shared, groups) }
        assertNull(r)
        return calls
    }

    @Test
    fun everyoneOffOnTheDownloadFolderWithAGroupSetsItsSetting() {
        val f = LibraryFolder(path = dl, shared = true, groups = listOf("g1"))
        assertEquals(
            listOf("POST /api/settings" to json("""{"download_dir_shared":false}""")),
            share(f, isDownloads = true, shared = false, groups = listOf("g1")),
        )
    }

    @Test
    fun everyoneOnOnTheDownloadFolderWithAGroupSetsItsSetting() {
        val f = LibraryFolder(path = dl, shared = false, groups = listOf("g1"))
        assertEquals(
            listOf("POST /api/settings" to json("""{"download_dir_shared":true}""")),
            share(f, isDownloads = true, shared = true, groups = listOf("g1")),
        )
    }

    @Test
    fun aGroupOnTheDownloadFolderKeepsItsPublicSharing() {
        val f = LibraryFolder(path = dl, shared = true, groups = emptyList())
        assertEquals(
            listOf("POST /api/library/add" to json("""{"path":"$dl","shared":true,"groups":["g1"],"scan":false}""")),
            share(f, isDownloads = true, shared = true, groups = listOf("g1")),
        )
    }

    @Test
    fun nobodyOnTheDownloadFolderDropsItsGroupsThenItsSetting() {
        val f = LibraryFolder(path = dl, shared = true, groups = listOf("g1"))
        assertEquals(
            listOf(
                "POST /api/library/add" to json("""{"path":"$dl","shared":true,"groups":[],"scan":false}"""),
                "POST /api/settings" to json("""{"download_dir_shared":false}"""),
            ),
            share(f, isDownloads = true, shared = false, groups = emptyList()),
        )
    }

    @Test
    fun everyoneOffOnTheDownloadFolderWithNoGroupSetsItsSetting() {
        val f = LibraryFolder(path = dl, shared = true, groups = emptyList())
        assertEquals(
            listOf("POST /api/settings" to json("""{"download_dir_shared":false}""")),
            share(f, isDownloads = true, shared = false, groups = emptyList()),
        )
    }

    @Test
    fun anotherFolderGoesThroughLibraryAdd() {
        val f = LibraryFolder(path = music, shared = false, groups = listOf("g1"))
        assertEquals(
            listOf("POST /api/library/add" to json("""{"path":"$music","shared":true,"groups":["g1"],"scan":false}""")),
            share(f, isDownloads = false, shared = true, groups = listOf("g1")),
        )
    }
}
