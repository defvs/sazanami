package io.github.defvs.sazanami.storage

import android.util.Log
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/**
 * Rescans of the granted folders, which nothing watches (SPEC §10, User folders): the node rescans them in full every
 * `rescan_minutes` on its own; [foreground] adds the quick one when the app comes back.
 */
object Rescans {
    private const val TAG = "szn.storage"

    /**
     * When the app comes to the foreground: the grants installed again (an SD card put back, a folder deleted), then,
     * once the node runs, a quick scan of every library folder (`POST /api/library/scan {"quick": true}`).
     * `reinstall` is false right after start, when the Application has just installed them.
     */
    fun foreground(scope: CoroutineScope, folders: FolderGrants, node: NodeController, reinstall: Boolean) {
        scope.launch(Dispatchers.IO) {
            if (reinstall) folders.installAll()
            if (node.awaitStarted() !is NodeState.Running) return@launch
            val r = node.api.post<JsonObject, JsonObject>("/api/library/scan", buildJsonObject { put("quick", true) })
            if (r is ApiResult.Failure) Log.w(TAG, "quick scan: ${r.message}")
        }
    }
}
