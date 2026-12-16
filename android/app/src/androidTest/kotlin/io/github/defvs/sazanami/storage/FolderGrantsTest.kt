package io.github.defvs.sazanami.storage

import android.net.Uri
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContract
import androidx.activity.result.contract.ActivityResultContracts
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.isSetUp
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.FileNotFoundException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.regex.Pattern
import kotlin.time.Duration.Companion.seconds

/**
 * On a device, with the system's real pickers driven by UiAutomator: a folder picked is granted, kept across a
 * restart of the grants, installed for the node and scanned through its grant; a folder gone is lost; another app's
 * folder and a volume's root are refused; a ZIP picked alone is installed read only.
 */
@RunWith(AndroidJUnit4::class)
class FolderGrantsTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val context = inst.targetContext
    private val device = UiDevice.getInstance(inst)
    private val services = AppServices.of(context)
    private val name = "szn-it-" + System.nanoTime().toString(16)

    @Suppress("DEPRECATION")
    private val shared = Environment.getExternalStorageDirectory().absolutePath
    private val dir = "$shared/Music/$name"

    private fun shell(cmd: String): String =
        ParcelFileDescriptor.AutoCloseInputStream(inst.uiAutomation.executeShellCommand(cmd)).use {
            it.readBytes().decodeToString()
        }

    @Before
    fun setUp() {
        shell("mkdir -p $dir/Album")
        shell("touch $dir/Album/notes.txt")
    }

    @After
    fun tearDown() {
        services.folders.release(dir)
        shell("rm -rf $dir $shared/Download/$name.zip")
    }

    /** Launches a picker from a plain activity and waits for its result while `drive` works the system's UI. */
    private fun <I, O> pick(contract: ActivityResultContract<I, O>, input: I, drive: () -> Unit): O? {
        var out: O? = null
        val done = CountDownLatch(1)
        ActivityScenario.launch(ComponentActivity::class.java).use { scenario ->
            scenario.onActivity { act ->
                act.activityResultRegistry.register("test", contract) {
                    out = it
                    done.countDown()
                }.launch(input)
            }
            drive()
            assertTrue("the picker returned", done.await(30, TimeUnit.SECONDS))
        }
        return out
    }

    private fun click(text: String, timeout: Long = 20_000) {
        val o = device.wait(Until.findObject(By.text(Pattern.compile("(?i)$text"))), timeout)
        assertNotNull("no \"$text\" on screen", o)
        o.click()
    }

    /** The real folder picker, opened at [dir]: "Use this folder", then "Allow". */
    private fun pickDir(): Uri {
        val uri = pick(Pickers.folder, services.folders.initialUri(dir)) {
            click("use this folder")
            click("allow")
        }
        assertNotNull("a folder was picked", uri)
        return uri!!
    }

    @Test
    fun aFolderPickedIsGrantedKeptAndInstalled() {
        val g = services.folders.accept(pickDir()).getOrThrow()
        assertEquals(dir, g.path)
        assertEquals(FolderGrant.State.Ok, g.state)
        assertTrue(context.contentResolver.persistedUriPermissions.any { it.uri == g.uri && it.isWritePermission })
        assertEquals(g, services.folders.covering("$dir/Album"))

        // As at the next start: the system's list is the list.
        val again = FolderGrants(context, services.node.dataDir).installAll()
        assertEquals(FolderGrant.State.Ok, again.single { it.path == dir }.state)

        services.folders.release(dir)
        assertTrue(context.contentResolver.persistedUriPermissions.none { it.uri == g.uri })
        // A grant above it (the device's Music folder granted by hand) may still cover it.
        assertTrue(services.folders.covering(dir)?.uri != g.uri)
    }

    /** What a download does in a granted folder, through the bridge: a missing document is not found, from every call. */
    @Test
    fun theBridgeMakesWritesAndRemovesBelowAGrant() {
        val g = services.folders.accept(pickDir()).getOrThrow()
        val tree = g.uri.toString()
        val top = DocumentsContract.getTreeDocumentId(g.uri)
        val gone = "$top/New Album/01.flac"
        for (call in listOf<() -> Unit>(
            { SafBridge.stat(tree, gone) },
            { SafBridge.children(tree, "$top/New Album") },
            { SafBridge.open(tree, gone, "r") },
            { SafBridge.create(tree, "$top/New Album", false, "01.flac") },
            { SafBridge.rename(tree, gone, "02.flac") },
            { SafBridge.delete(tree, gone) },
        )) {
            val e = runCatching(call).exceptionOrNull()
            assertTrue("$e", e is FileNotFoundException)
        }

        val album = SafBridge.create(tree, top, true, "New Album")
        assertEquals("$top/New Album", album)
        val track = SafBridge.create(tree, album, false, "01.flac.part")
        val fd = ParcelFileDescriptor.adoptFd(SafBridge.open(tree, track, "rwt"))
        ParcelFileDescriptor.AutoCloseOutputStream(fd).use { it.write(ByteArray(1000) { 7 }) }
        val named = SafBridge.rename(tree, track, "01.flac")
        assertEquals("$album/01.flac", named)
        assertEquals("1000", SafBridge.stat(tree, named)[3])
        val moved = SafBridge.move(tree, named, album, "$top/Album")
        assertEquals("$top/Album/01.flac", moved)
        val names = SafBridge.children(tree, "$top/Album").toList().chunked(5).map { it[1].orEmpty() }
        assertEquals(listOf("01.flac", "notes.txt"), names.sorted())
        SafBridge.delete(tree, album)
        assertTrue(runCatching { SafBridge.stat(tree, album) }.exceptionOrNull() is FileNotFoundException)
        assertEquals("1000", shell("stat -c %s $dir/Album/01.flac").trim())
    }

    @Test
    fun aFolderGoneIsLost() {
        assertEquals(dir, services.folders.accept(pickDir()).getOrThrow().path)
        shell("rm -rf $dir")
        val all = services.folders.installAll()
        assertEquals(FolderGrant.State.Lost, all.single { it.path == dir }.state)
        // Lost for the node unless a working grant above it covers it (then it is only a folder gone).
        val above = all.any { it.path != dir && it.state == FolderGrant.State.Ok && it.covers(dir) }
        assertEquals(if (above) emptyList() else listOf(dir), services.folders.lost(listOf(dir)))
    }

    @Test
    fun otherAppsFoldersAndVolumeRootsAreRefused() {
        val cloud = DocumentsContract.buildTreeDocumentUri("com.example.cloud.documents", "root:Music")
        val e1 = services.folders.accept(cloud).exceptionOrNull()
        assertTrue("$e1", e1 is GrantRefused.OtherProvider)
        assertTrue(e1!!.message!!.contains("cloud"))
        val root = DocumentsContract.buildTreeDocumentUri(StoragePaths.AUTHORITY, "${StoragePaths.PRIMARY}:")
        assertTrue(services.folders.accept(root).exceptionOrNull() is GrantRefused.VolumeRoot)
        val gone = DocumentsContract.buildTreeDocumentUri(StoragePaths.AUTHORITY, "0000-0001:Music")
        assertTrue(services.folders.accept(gone).exceptionOrNull() is GrantRefused.NoVolume)
    }

    @Test
    fun aLibraryFolderIsScannedThroughItsGrant() = runBlocking {
        val node = services.node
        if (!node.state.value.isSetUp) {
            val key = File(context.cacheDir, "it-root.key").apply { delete() }
            val mode = ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_WRITE_ONLY
            val fd = ParcelFileDescriptor.open(key, mode)
            val made = node.createIdentity(fd, passphrase = null, label = "Storage test").getOrThrow()
            assertTrue(made.identity.identity.startsWith("szn1"))
            key.delete()
        }
        node.start()
        assertTrue(node.awaitStarted(90.seconds) is NodeState.Running)
        val g = services.folders.accept(pickDir()).getOrThrow()
        val api = services.api
        val add = api.post<JsonObject, JsonObject>(
            "/api/library/add",
            buildJsonObject {
                put("path", g.path)
                put("shared", false)
                put("scan", false)
            },
        )
        assertTrue("add: $add", add is ApiResult.Ok)
        try {
            val full = api.post<JsonObject, JsonObject>("/api/library/scan", buildJsonObject { put("path", g.path) })
            assertTrue("scan: $full", full is ApiResult.Ok)
            val rep = (full as ApiResult.Ok).value
            assertEquals(rep.toString(), 1L, rep.reports().sumOf { it["indexed"]!!.jsonPrimitive.long })

            val quick = api.post<JsonObject, JsonObject>(
                "/api/library/scan",
                buildJsonObject {
                    put("path", g.path)
                    put("quick", true)
                },
            )
            val q = (quick as ApiResult.Ok).value
            assertEquals(q.toString(), 1L, q.reports().sumOf { it["folders_kept"]!!.jsonPrimitive.long })
        } finally {
            api.post<JsonObject, JsonObject>("/api/library/remove", buildJsonObject { put("path", g.path) })
        }
    }

    /** The scan answer's reports (one per library folder scanned). */
    private fun JsonObject.reports(): List<JsonObject> = this["reports"]!!.jsonArray.map { it.jsonObject }

    @Test
    fun aZipPickedAloneIsInstalledReadOnly() {
        val zip = File(context.getExternalFilesDir(null), "$name.zip")
        java.util.zip.ZipOutputStream(zip.outputStream()).use { z ->
            z.putNextEntry(java.util.zip.ZipEntry("notes.txt"))
            z.write("hello".toByteArray())
            z.closeEntry()
        }
        shell("cp ${zip.path} $shared/Download/$name.zip")
        zip.delete()
        val inDownload = object : ActivityResultContracts.OpenDocument() {
            override fun createIntent(context: android.content.Context, input: Array<String>) =
                super.createIntent(context, input).putExtra(
                    DocumentsContract.EXTRA_INITIAL_URI,
                    DocumentsContract.buildDocumentUri(StoragePaths.AUTHORITY, "${StoragePaths.PRIMARY}:Download"),
                )
        }
        val uri = pick(inDownload, Pickers.ZIP_TYPES) { click(Pattern.quote("$name.zip")) }
        assertNotNull(uri)
        val path = Picked.zip(context, uri!!)
        assertTrue(path, Regex("/szn-picked/[0-9a-f]{16}/${Regex.escape(name)}\\.zip").matches(path))
    }
}
