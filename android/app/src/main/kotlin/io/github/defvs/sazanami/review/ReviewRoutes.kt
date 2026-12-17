package io.github.defvs.sazanami.review

import io.github.defvs.sazanami.nav.Route
import kotlinx.serialization.Serializable

// Routes used inside the review only (ui-dl).

/** The tags of one audio file of an import, to edit. [id]: the import; [path]: the file's path in it. */
@Serializable
data class ReviewTags(val id: String, val path: String) : Route {
    override val fullScreen get() = true
}

/** A text file of an import (a log, a cue sheet), from the import's own `texts`, at [line] (from 1; 0 for none). */
@Serializable
data class ImportText(val id: String, val path: String, val line: Int = 0) : Route {
    override val fullScreen get() = true
}

/**
 * The first start's review of each rip ticked on the Rips step, one after the other: [paths] left to review, the
 * first one on screen.
 */
@Serializable
data class SetupReview(val paths: List<String>) : Route {
    override val fullScreen get() = true
}
