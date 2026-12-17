package io.github.defvs.sazanami.core

import android.content.Context
import androidx.compose.runtime.staticCompositionLocalOf
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.backup.Backups
import io.github.defvs.sazanami.ffi.SznNode
import io.github.defvs.sazanami.nav.NavRequests
import io.github.defvs.sazanami.player.PlayerController
import io.github.defvs.sazanami.player.SessionPlayerController
import io.github.defvs.sazanami.platform.Platform
import io.github.defvs.sazanami.storage.FolderGrants
import io.github.defvs.sazanami.theme.ThemePrefs
import java.io.File

/**
 * The app's single instances, made once by [SznApplication]: get them with [AppServices.of] (a Context) or
 * [LocalAppServices] (Compose). Areas add their own singletons here (append only).
 */
class AppServices(context: Context) {
    private val app = context.applicationContext

    /** The node in this process. Its data folder: `noBackupFilesDir/node` (never in cloud backups). */
    val node: NodeController = NodeController(SznNode(File(app.noBackupFilesDir, "node").path))

    /** The node's API. */
    val api: SznApi get() = node.api

    /** The look the user chose. */
    val theme: ThemePrefs = ThemePrefs(app)

    /** Routes asked for from outside the shell. */
    val navRequests: NavRequests = NavRequests()

    /** The folders the user granted (docs/android/storage.md). */
    val folders: FolderGrants = FolderGrants(app, node.dataDir)

    /** The player (player): play tracks, the queue, what plays. Made on first use, on the main thread. */
    val player: PlayerController by lazy { SessionPlayerController(app) { api } }
    /** The platform layer: services, jobs, notifications, permissions, Quit, Restart (plat). */
    val platform: Platform = Platform(app, node, navRequests)

    /** Backups: the copy for Android's backup, the one it brought back, the app's preferences kept, a restore. */
    val backup: Backups = Backups(app, node, theme)

    companion object {
        /** The app's services, from any Context of the app. */
        fun of(context: Context): AppServices = (context.applicationContext as SznApplication).services
    }
}

/** The app's services in Compose. */
val LocalAppServices = staticCompositionLocalOf<AppServices> { error("no AppServices: inside the app's shell only") }
