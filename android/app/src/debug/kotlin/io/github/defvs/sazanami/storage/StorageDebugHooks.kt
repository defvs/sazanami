package io.github.defvs.sazanami.storage

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResultLauncher
import androidx.core.net.toUri
import androidx.lifecycle.lifecycleScope
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.core.AppServices
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/**
 * Storage test commands for debug builds, as intent extras of the launcher activity (see `core.DebugHooks`):
 *
 * - `szn.pickFolder` `library|download|grant`: the system's folder picker (opened at `szn.at`, a device path, when
 *   given); the folder is granted, then added as a library folder (scanned), made the download folder, or only
 *   granted. A refusal shows its message.
 * - `szn.accept` `<tree URI>`: a folder as if the picker had returned it (only granted): for the refusals of folders
 *   the emulator's picker cannot offer (another app's, a USB drive's root).
 * - `szn.pickZip` `import`: the system's file picker for a ZIP, then `POST /api/import` with its path.
 * - `szn.grants` `log`: the grants and their states.
 * - `szn.scan` `quick|full`: a scan of every library folder, its report logged (with its time).
 * - `szn.get` `<route>`, or `szn.post` `<route>` with `szn.body` `<JSON object>` (default `{}`): one API request,
 *   its answer logged, for the checks a screen does not offer yet (following a desktop node, downloads, settings).
 *
 * Outcomes go to logcat, tag `szn-debug`.
 */
internal object StorageDebugHooks {
    private const val TAG = "szn-debug"

    fun handle(activity: Activity, services: AppServices, intent: Intent) {
        val act = activity as ComponentActivity
        intent.getStringExtra("szn.pickFolder")?.let { what ->
            val at = intent.getStringExtra("szn.at")?.let(services.folders::initialUri)
            pick(act, "szn.debug.folder", Pickers.folder, at) { uri -> uri?.let { folder(act, services, what, it) } }
        }
        intent.getStringExtra("szn.accept")?.let { folder(act, services, "grant", it.toUri()) }
        intent.getStringExtra("szn.pickZip")?.let {
            pick(act, "szn.debug.zip", Pickers.zip, Pickers.ZIP_TYPES) { uri -> uri?.let { zip(act, services, it) } }
        }
        intent.getStringExtra("szn.grants")?.let {
            for (g in services.folders.grants.value) Log.i(TAG, "grant: ${g.path} ${g.state} ${g.uri}")
            for (p in services.folders.problems) Log.i(TAG, "grant problem: $p")
        }
        request(act, services, intent)
        intent.getStringExtra("szn.scan")?.let { how ->
            act.lifecycleScope.launch {
                services.node.awaitStarted()
                val body = buildJsonObject { put("quick", how == "quick") }
                val started = System.nanoTime()
                val r = services.api.post<JsonObject, JsonObject>("/api/library/scan", body)
                val ms = (System.nanoTime() - started) / 1_000_000
                when (r) {
                    is ApiResult.Ok -> Log.i(TAG, "scan $how: $ms ms: ${r.value}")
                    is ApiResult.Failure -> Log.w(TAG, "scan $how: ${r.message}")
                }
            }
        }
    }

    /** One API request from the extras, its answer logged in pieces (logcat cuts long lines). */
    private fun request(act: ComponentActivity, services: AppServices, intent: Intent) {
        val get = intent.getStringExtra("szn.get")
        val post = intent.getStringExtra("szn.post")
        val route = get ?: post ?: return
        val body = intent.getStringExtra("szn.body") ?: "{}"
        act.lifecycleScope.launch {
            services.node.awaitStarted()
            val r = if (get != null) {
                services.api.get<JsonElement>(route)
            } else {
                services.api.post<JsonElement, JsonElement>(route, Json.parseToJsonElement(body))
            }
            val text = when (r) {
                is ApiResult.Ok -> "${if (get != null) "GET" else "POST"} $route: ${r.value}"
                is ApiResult.Failure -> "${if (get != null) "GET" else "POST"} $route failed: ${r.message}"
            }
            text.chunked(3000).forEach { Log.i(TAG, it) }
        }
    }

    /** Launches a picker once, outside the activity's own registrations. */
    private fun <I, O> pick(
        act: ComponentActivity,
        key: String,
        contract: androidx.activity.result.contract.ActivityResultContract<I, O>,
        input: I,
        done: (O) -> Unit,
    ) {
        var launcher: ActivityResultLauncher<I>? = null
        launcher = act.activityResultRegistry.register(key, contract) { out ->
            launcher?.unregister()
            done(out)
        }
        launcher.launch(input)
    }

    private fun folder(act: ComponentActivity, services: AppServices, what: String, uri: Uri) {
        val grant = services.folders.accept(uri).getOrElse { e ->
            Log.w(TAG, "folder refused: ${e.message}")
            Toast.makeText(act, e.message, Toast.LENGTH_LONG).show()
            return
        }
        Log.i(TAG, "folder granted: ${grant.path}")
        act.lifecycleScope.launch {
            services.node.awaitStarted()
            val r = when (what) {
                "library" -> services.api.post<JsonObject, JsonObject>(
                    "/api/library/add",
                    buildJsonObject {
                        put("path", grant.path)
                        put("shared", true)
                        put("scan", true)
                    },
                )
                "download" -> services.api.post<JsonObject, JsonObject>(
                    "/api/settings",
                    buildJsonObject { put("download_dir", grant.path) },
                )
                else -> return@launch
            }
            when (r) {
                is ApiResult.Ok -> Log.i(TAG, "folder $what: ${r.value}")
                is ApiResult.Failure -> Log.w(TAG, "folder $what: ${r.message}")
            }
        }
    }

    private fun zip(act: ComponentActivity, services: AppServices, uri: Uri) {
        val path = try {
            Picked.zip(act, uri)
        } catch (e: java.io.IOException) {
            Log.w(TAG, "zip refused: ${e.message}")
            Toast.makeText(act, e.message, Toast.LENGTH_LONG).show()
            return
        }
        Log.i(TAG, "zip picked: $path")
        act.lifecycleScope.launch {
            services.node.awaitStarted()
            val body = buildJsonObject { put("path", path) }
            when (val r = services.api.post<JsonObject, JsonObject>("/api/import", body)) {
                is ApiResult.Ok -> Log.i(TAG, "import: ${r.value}")
                is ApiResult.Failure -> Log.w(TAG, "import: ${r.message}")
            }
        }
    }
}
