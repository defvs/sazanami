package io.github.defvs.sazanami.review

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route

/** The review's screens and the text viewer (ui-dl). */
fun EntryProviderScope<NavKey>.reviewEntries(nav: Navigator) {
    entry<Route.Review> { r -> ReviewScreen(nav, r.id) }
    entry<Route.Text> { r -> TextScreen(nav, TextSource.Blob(r.hash, r.release, r.path.ifEmpty { r.name }), r.name) }
    entry<ReviewTags> { r -> TagEditorScreen(nav, r.id, r.path) }
    entry<ImportText> { r -> TextScreen(nav, TextSource.Import(r.id, r.path), r.path, r.line) }
    entry<SetupReview> { r -> SetupReviewScreen(nav, r.paths) }
}
