package io.github.defvs.sazanami.nav

import androidx.annotation.StringRes
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.LibraryMusic
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.LibraryMusic
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.ui.graphics.vector.ImageVector
import io.github.defvs.sazanami.R

/** The tabs of the navigation bar (phones) or rail (tablets), each with its own back stack. */
enum class Tab(
    val root: Route,
    @param:StringRes val label: Int,
    val icon: ImageVector,
    val selectedIcon: ImageVector,
) {
    Library(Route.Library, R.string.tab_library, Icons.Outlined.LibraryMusic, Icons.Filled.LibraryMusic),
    Downloads(Route.Downloads, R.string.tab_downloads, Icons.Outlined.Download, Icons.Filled.Download),
    Settings(Route.Settings, R.string.tab_settings, Icons.Outlined.Settings, Icons.Filled.Settings),
    ;

    companion object {
        /** The tab the app opens on, and the one Back leads to from another tab's first screen. */
        val Start = Library
    }
}
