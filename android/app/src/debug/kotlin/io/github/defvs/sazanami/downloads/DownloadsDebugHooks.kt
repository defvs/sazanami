package io.github.defvs.sazanami.downloads

import android.content.Intent
import android.util.Log
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.nav.Route

/**
 * The downloads area's test commands for debug builds (see the core DebugHooks for how to send them):
 * `szn.dl` with one of
 *
 * - `page:<release>` or `page:<release>:<pcm>,<pcm>`: the download page of a release (some tracks ticked);
 * - `tracks:<release>/<pcm>,<release>/<pcm>`: the download page for tracks of several releases;
 * - `job:<id>`: a download's details; `import`: the Import sheet; `review:<import id>`: a review;
 * - `text:<hash>` or `text:<hash>:<release>:<path>`: the text screen; `rips`: the setup's rips step.
 *
 * Outcomes go to logcat, tag `szn-debug`.
 */
internal object DownloadsDebugHooks {
    private const val TAG = "szn-debug"

    fun handle(services: AppServices, intent: Intent) {
        val arg = intent.getStringExtra("szn.dl") ?: return
        val route = route(arg)
        if (route == null) {
            Log.w(TAG, "dl: cannot read $arg")
            return
        }
        Log.i(TAG, "dl: $route")
        services.navRequests.open(route)
    }

    private fun route(arg: String): Route? {
        val kind = arg.substringBefore(':')
        val rest = arg.substringAfter(':', "")
        return when (kind) {
            "page" -> {
                val release = rest.substringBefore(':').ifEmpty { return null }
                val pcms = rest.substringAfter(':', "").split(',').filter { it.isNotBlank() }
                Route.DownloadPage(release, pcms)
            }
            "tracks" -> rest.split(',').filter { '/' in it }
                .map { Route.DownloadTracks.Pick(it.substringBefore('/'), it.substringAfter('/')) }
                .takeIf { it.isNotEmpty() }?.let { Route.DownloadTracks(it) }
            "job" -> rest.ifEmpty { null }?.let { Route.DownloadJob(it) }
            "import" -> Route.Import
            "review" -> rest.ifEmpty { null }?.let { Route.Review(it) }
            "text" -> {
                val parts = rest.split(':', limit = 3)
                val hash = parts[0].ifEmpty { return null }
                val path = parts.getOrElse(2) { "" }
                Route.Text(hash, path.substringAfterLast('/').ifEmpty { hash.take(12) }, parts.getOrElse(1) { "" }, path)
            }
            "rips" -> Route.SetupRips
            else -> null
        }
    }
}
