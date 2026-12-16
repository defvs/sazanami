package io.github.defvs.sazanami.core

import android.app.Activity
import android.content.Intent
import android.os.ParcelFileDescriptor
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.nav.Tab
import io.github.defvs.sazanami.storage.StorageDebugHooks
import io.github.defvs.sazanami.theme.ThemeMode
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import java.io.File

/**
 * Test commands for debug builds, as intent extras of the launcher activity (`adb shell am start -n
 * io.github.defvs.sazanami.debug/io.github.defvs.sazanami.core.MainActivity --es <extra> <value>`):
 *
 * - `szn.theme` `system|light|dark`, `szn.dynamic` `true|false`: the look (kept, as the settings would);
 * - `szn.newIdentity` `<name>`: sets the node up with a new identity, no passphrase, its root key file in the
 *   app's files (`debug/root.key`), its words not kept; then starts the node and leaves the setup flow;
 * - `szn.connect` `<multiaddr>`: asks the node to connect to a peer (`POST /api/peers/connect`);
 * - `szn.tab` `library|downloads|settings`: shows that tab;
 * - the storage commands of [StorageDebugHooks] (`szn.pickFolder`, `szn.accept`, `szn.pickZip`, `szn.grants`,
 *   `szn.scan`) and its API requests (`szn.get`, `szn.post`).
 *
 * Outcomes go to logcat, tag `szn-debug`.
 */
internal object DebugHooks {
    private const val TAG = "szn-debug"

    @Serializable
    private data class Connect(val addr: String)

    fun handle(activity: Activity, services: AppServices, intent: Intent) {
        val scope = (activity as ComponentActivity).lifecycleScope
        StorageDebugHooks.handle(activity, services, intent)
        intent.getStringExtra("szn.theme")?.let { m ->
            ThemeMode.entries.firstOrNull { it.name.equals(m, ignoreCase = true) }?.let(services.theme::setMode)
        }
        intent.getStringExtra("szn.dynamic")?.toBooleanStrictOrNull()?.let(services.theme::setDynamic)
        intent.getStringExtra("szn.tab")?.let { t ->
            Tab.entries.firstOrNull { it.name.equals(t, ignoreCase = true) }?.let { services.navRequests.open(it.root) }
        }
        intent.getStringExtra("szn.newIdentity")?.let { name ->
            scope.launch {
                val file = File(activity.filesDir, "debug/root.key").apply { parentFile?.mkdirs(); delete() }
                val fd = ParcelFileDescriptor.open(
                    file,
                    ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_WRITE_ONLY,
                )
                services.node.createIdentity(fd, passphrase = null, label = "Debug").fold(
                    onSuccess = { made ->
                        Log.i(TAG, "identity created: ${made.identity.identity}")
                        services.node.start()
                        services.node.awaitStarted()
                        if (name.isNotBlank()) {
                            val r = services.api.post<JsonObject, Map<String, String>>("/api/profile", mapOf("name" to name))
                            if (r is ApiResult.Failure) Log.w(TAG, "profile: ${r.message}")
                        }
                        services.navRequests.finishSetup()
                    },
                    onFailure = { Log.w(TAG, "identity: ${it.message}") },
                )
            }
        }
        intent.getStringExtra("szn.connect")?.let { addr ->
            scope.launch {
                services.node.awaitStarted()
                when (val r = services.api.post<JsonObject, Connect>("/api/peers/connect", Connect(addr))) {
                    is ApiResult.Ok -> Log.i(TAG, "connect: ${r.value}")
                    is ApiResult.Failure -> Log.w(TAG, "connect: ${r.message}")
                }
            }
        }
        // player: szn.play, szn.playNext, szn.addToQueue, szn.player, szn.follow (see player.PlayerDebugHooks).
        io.github.defvs.sazanami.player.PlayerDebugHooks.handle(activity, services, intent)
        // downloads: szn.dl (see downloads.DownloadsDebugHooks).
        io.github.defvs.sazanami.downloads.DownloadsDebugHooks.handle(services, intent)
    }
}
