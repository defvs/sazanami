package io.github.defvs.sazanami.library

import android.content.Context
import androidx.compose.runtime.Immutable
import androidx.core.content.edit
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.net.URLEncoder

/** The Library's views: the start (no chip) or one category. */
enum class Category(val kind: String) { All("all"), Users("users"), Releases("releases"), Tracks("tracks"), Artists("artists") }

/** How results are ordered (`sort`); [Release] and [Length] only for tracks. */
enum class Sort(val param: String) { Relevance("relevance"), Date("date"), Title("title"), Artist("artist"), Release("release"), Length("length") }

/** The release classes, in the API's order. `local` is not a Show choice: From's "Here, unsigned" keeps it. */
val CLASS_ORDER = listOf("net", "local", "shared", "unshared", "own")

/** The Show choices: the classes but `local`, then what trusted users alone bring. */
val SHOW_ORDER = listOf("net", "shared", "unshared", "own", "trusted")

/** The release kinds the Type choices offer. */
val KIND_ORDER = listOf("cd", "digital", "vinyl", "cassette")

/**
 * The Library's filters and sort (the desktop's filter pane). [hidden] holds the Show choices left out, [kindsOff]
 * the kinds, [formatsOff] the formats (`16/44.1`), [sourcesOff] the sources (`public`, `unsigned`, group ids); years
 * are 0 for any.
 */
@Immutable
@Serializable
data class LibFilters(
    val hidden: Set<String> = emptySet(),
    val sourcesOff: Set<String> = emptySet(),
    val kindsOff: Set<String> = emptySet(),
    val formatsOff: Set<String> = emptySet(),
    val yearFrom: Int = 0,
    val yearTo: Int = 0,
) {
    /** Whether something is left out (the Filters button shows a dot). */
    fun filtered(sourceKeys: List<String>): Boolean =
        hidden.isNotEmpty() || kindsOff.isNotEmpty() || formatsOff.isNotEmpty() ||
            sourceKeys.any { it in sourcesOff } || yearFrom > 0 || yearTo > 0

    /** The kept filters across restarts: what is shown and where from, as on the desktop. */
    fun kept(): LibFilters = LibFilters(hidden = hidden, sourcesOff = sourcesOff)
}

/**
 * The filters and sort as `GET /api/browse` takes them (filters only when they leave something out), as the
 * desktop's `Nav.params`. [sourceKeys]: `public`, `unsigned`, then the ids of the groups whose records the node
 * holds; [formats]: the formats the node offers. A value `none` means nothing can match (no request then).
 */
fun browseParams(f: LibFilters, sort: Sort, desc: Boolean, sourceKeys: List<String>, formats: List<String>): List<Pair<String, String>> {
    val p = mutableListOf<Pair<String, String>>()
    // `trusted` goes with the classes whenever they are sent; `local` always goes: From's `unsigned` keeps or leaves
    // out those releases.
    val cl = CLASS_ORDER.filter { it == "local" || it !in f.hidden }
    val src = sourceKeys.filter { it !in f.sourcesOff }
    val srcOff = src.size < sourceKeys.size
    val from = if (srcOff) src.map { if (it == "public" || it == "unsigned") it else "group:$it" } else emptyList()
    val trusted = "trusted" !in f.hidden
    val none = src.isEmpty() || (cl.size == 1 && "unsigned" !in src)
    if (cl.size < CLASS_ORDER.size || !trusted || srcOff) {
        p += "show" to if (none) "none" else (cl + (if (trusted) listOf("trusted") else emptyList()) + from).joinToString(",")
    }
    val kinds = KIND_ORDER.filter { it !in f.kindsOff }
    if (kinds.size < KIND_ORDER.size) p += "type" to kinds.ifEmpty { listOf("none") }.joinToString(",")
    if (f.formatsOff.isNotEmpty()) {
        val on = formats.filter { it !in f.formatsOff }
        p += "format" to on.ifEmpty { listOf("none") }.joinToString(",")
    }
    if (f.yearFrom > 0) p += "from" to f.yearFrom.toString()
    if (f.yearTo > 0) p += "to" to f.yearTo.toString()
    if (sort != Sort.Relevance) {
        p += "sort" to sort.param
        if (desc) p += "desc" to "true"
    }
    return p
}

/** Whether these parameters can match nothing (a `none` value): the app then asks nothing. */
fun matchesNothing(params: List<Pair<String, String>>): Boolean =
    params.any { (k, v) -> (k == "show" || k == "type" || k == "format") && v == "none" }

/** `path?a=b&c=d`, the values escaped. */
fun withQuery(path: String, params: List<Pair<String, String>>): String =
    if (params.isEmpty()) path else path + (if ('?' in path) "&" else "?") + params.joinToString("&") { (k, v) -> "$k=${enc(v)}" }

/** A query value or path segment escaped (spaces as `%20`). */
fun enc(s: String): String = URLEncoder.encode(s, "UTF-8").replace("+", "%20")

/** The formats a filter pane offers: those found and those left out (so they can be ticked again), by bits then rate. */
fun offeredFormats(found: List<String>, off: Set<String>): List<String> =
    (found + off).distinct().sortedWith(compareBy({ it.substringBefore('/').toDoubleOrNull() ?: 0.0 }, { it.substringAfter('/').toDoubleOrNull() ?: 0.0 }))

/** Where the kept filters live (the app's private preferences). */
class LibPrefs(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("library", Context.MODE_PRIVATE)

    fun filters(): LibFilters = try {
        prefs.getString(KEY, null)?.let { Json.decodeFromString(LibFilters.serializer(), it) } ?: LibFilters()
    } catch (_: Exception) {
        LibFilters()
    }

    fun save(f: LibFilters) {
        prefs.edit { putString(KEY, Json.encodeToString(LibFilters.serializer(), f.kept())) }
    }

    private companion object {
        const val KEY = "filters"
    }
}
