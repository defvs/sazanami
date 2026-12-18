package io.github.defvs.sazanami.nav

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.backup.backupEntries
import io.github.defvs.sazanami.downloads.downloadsEntries
import io.github.defvs.sazanami.groups.groupsEntries
import io.github.defvs.sazanami.library.libraryEntries
import io.github.defvs.sazanami.platform.platformEntries
import io.github.defvs.sazanami.player.playerEntries
import io.github.defvs.sazanami.review.reviewEntries
import io.github.defvs.sazanami.settings.settingsEntries
import io.github.defvs.sazanami.setup.setupEntries

/**
 * The nav graph: every area registers its screens in its own `<area>Entries` function (in its package), called
 * from here. An area adding screens edits only its own function; a new area adds one line here.
 */
fun EntryProviderScope<NavKey>.appEntries(nav: Navigator) {
    libraryEntries(nav)
    playerEntries(nav)
    downloadsEntries(nav)
    reviewEntries(nav)
    setupEntries(nav)
    settingsEntries(nav)
    groupsEntries(nav)
    platformEntries(nav)
    backupEntries(nav)
}
