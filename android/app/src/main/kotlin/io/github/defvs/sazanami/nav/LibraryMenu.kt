package io.github.defvs.sazanami.nav

import android.app.Activity
import androidx.annotation.StringRes
import androidx.compose.material3.SnackbarHostState
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.core.AppServices
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/** What a menu entry can use when chosen. */
class MenuContext(
    val nav: Navigator,
    val services: AppServices,
    /** The screen's scope, for API calls. */
    val scope: CoroutineScope,
    /** The screen's snackbar, for an outcome or a failure. */
    val snackbar: SnackbarHostState,
    val activity: Activity,
)

/** An entry of a top-bar menu. */
class MenuEntry(@param:StringRes val label: Int, val onClick: MenuContext.() -> Unit)

/**
 * The Library tab's top-bar menu (the Library screen shows these in order). Each area owns its entries: change
 * only your own; add new ones at the end of your area's lines.
 */
object LibraryMenu {
    val entries: List<MenuEntry> = listOf(
        // downloads (ui-dl)
        MenuEntry(R.string.menu_import) { nav.navigate(Route.Import) },
        // library (ui-lib)
        MenuEntry(R.string.menu_sync) {
            scope.launch {
                val r = services.api.post<JsonObject>("/api/sync")
                if (r is ApiResult.Failure) snackbar.showSnackbar(r.message)
            }
        },
        MenuEntry(R.string.menu_rescan) {
            scope.launch {
                val r = services.api.post<JsonObject>("/api/library/scan")
                if (r is ApiResult.Failure) snackbar.showSnackbar(r.message)
            }
        },
        // settings and groups (ui-set)
        MenuEntry(R.string.menu_follow) { nav.navigate(Route.FollowLink()) },
        MenuEntry(R.string.menu_group_new) { nav.navigate(Route.GroupNew) },
        MenuEntry(R.string.menu_group_join) { nav.navigate(Route.GroupJoin()) },
        // platform (plat)
        MenuEntry(R.string.menu_quit) {
            scope.launch {
                services.node.stop()
                activity.finishAndRemoveTask()
            }
        },
    )
}
