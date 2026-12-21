package io.github.defvs.sazanami.library

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.serialization.KSerializer
import kotlinx.serialization.serializer

/** The node's state the library pages share: its identity, groups and the catalog's version (`GET /api/status`). */
object LibState {
    private val mutable = MutableStateFlow(LibStatus())

    /** The last status read by a library page. */
    val status: StateFlow<LibStatus> = mutable

    /** Bumped when an action here changed what the library shows (a sync that stored entries, a follow…). */
    private val changes = MutableStateFlow(0)
    val changed: StateFlow<Int> = changes

    fun update(s: LibStatus) {
        mutable.value = s
    }

    fun touch() {
        changes.value++
    }

    /** The main identity's key. */
    val mainKey: String get() = status.value.identity

    /** Reads the status; true when the catalog changed since the last read (not on the first). */
    suspend fun poll(api: SznApi): Boolean {
        val s = (api.get<LibStatus>("/api/status") as? ApiResult.Ok)?.value ?: return false
        val before = status.value.catalog
        update(s)
        return before != null && s.catalog != null && before != s.catalog
    }
}

/** A row's key in the library's lists (their lazy items are keyed by it): a row read twice is listed once. */
fun rowKey(row: Any?): Any? = when (row) {
    is ReleaseRow -> "r:" + row.id
    is TrackRow -> "t:" + row.key
    is UserRow -> "u:" + row.key
    is ArtistRow -> "a:" + row.name
    else -> row
}

/**
 * A list read a page at a time from `GET /api/browse` ([path] with its query, without `offset` and `limit`), kept
 * in place when read again (the library changed). [key]: a row's key in the list; a row already listed is not added
 * again.
 */
class Pager<T>(
    private val api: SznApi,
    private val serializer: KSerializer<BrowsePage<T>>,
    val pageSize: Int,
    private val key: (T) -> Any? = ::rowKey,
    private val onPage: (BrowsePage<T>) -> Unit,
) {
    val items = mutableStateListOf<T>()
    var total by mutableIntStateOf(0)
        private set
    var loading by mutableStateOf(false)
        private set
    var ready by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    private var next: Int? = 0
    private var path: String? = null
    private var gen = 0

    /** To read again once the page loading is in: asked meanwhile, or a page brought rows already listed. */
    private var stale = false

    val hasMore: Boolean get() = next != null

    /** Starts over with [path] (null: nothing to read). */
    suspend fun reset(path: String?) {
        gen++
        this.path = path
        items.clear()
        total = 0
        next = if (path == null) null else 0
        ready = path == null
        error = null
        loading = false
        stale = false
        if (path != null) more()
    }

    /** Reads the next page. */
    suspend fun more() {
        val p = path ?: return
        val at = next ?: return
        if (loading) return
        val g = gen
        loading = true
        val r = api.call("GET", withQuery(p, listOf("offset" to at.toString(), "limit" to pageSize.toString())), null, serializer)
        if (g != gen) return
        loading = false
        when (r) {
            is ApiResult.Ok -> {
                val v = r.value
                if (at == 0) items.clear()
                // The node pages by offset over the catalog as it is now: after a change (a scan, a sync), a page can
                // start with rows already listed. They are left out, and the list is read again in place.
                val listed = items.mapTo(HashSet()) { key(it) }
                val rows = v.items.filter { listed.add(key(it)) }
                if (rows.size < v.items.size) stale = true
                items.addAll(rows)
                total = v.total
                next = v.next
                ready = true
                error = null
                onPage(v)
            }
            is ApiResult.Failure -> error = r.message
        }
        if (stale) refresh()
    }

    /** Reads what is shown again, in place. */
    suspend fun refresh() {
        val p = path ?: return
        if (loading) {
            stale = true
            return
        }
        stale = false
        val g = gen
        val want = maxOf(pageSize, items.size)
        val fresh = mutableListOf<T>()
        var at = 0
        var last: BrowsePage<T>? = null
        loading = true
        while (at < want) {
            val limit = minOf(MAX_LIMIT, want - at)
            val r = api.call("GET", withQuery(p, listOf("offset" to at.toString(), "limit" to limit.toString())), null, serializer)
            if (g != gen) return
            val v = (r as? ApiResult.Ok)?.value ?: break
            fresh.addAll(v.items)
            last = v
            if (v.next == null) break
            at = v.next
        }
        loading = false
        val v = last ?: return
        val listed = HashSet<Any?>()
        val rows = fresh.filter { listed.add(key(it)) }
        if (rows != items.toList()) {
            items.clear()
            items.addAll(rows)
        }
        total = v.total
        next = v.next
        ready = true
        error = null
        onPage(v)
        if (stale) refresh()
    }

    private companion object {
        const val MAX_LIMIT = 500
    }
}

/**
 * The Library tab's state: the search, the chip, the filters and sort, what they find (the start's sections, or a
 * category a page at a time), the tracks picked.
 */
class LibraryModel(private val api: SznApi, private val prefs: LibPrefs?) : ViewModel() {
    var query by mutableStateOf("")
        private set
    var category by mutableStateOf(Category.All)
        private set
    var filters by mutableStateOf(prefs?.filters() ?: LibFilters())
        private set
    var sort by mutableStateOf(Sort.Relevance)
        private set
    var desc by mutableStateOf(false)
        private set

    /** The formats the node offers (and those left out), for the filter pane. */
    var formats by mutableStateOf<List<String>>(emptyList())
        private set

    /** Whether the node still reads tags (the results load again soon). */
    var reading by mutableStateOf(false)
        private set

    /** The start's or a search's sections (category All). */
    var all by mutableStateOf<BrowseAll?>(null)
        private set
    var allLoading by mutableStateOf(false)
        private set
    var allError by mutableStateOf<String?>(null)
        private set

    val releases = Pager(api, serializer<BrowsePage<ReleaseRow>>(), 60, onPage = ::found)
    val tracks = Pager(api, serializer<BrowsePage<TrackRow>>(), 200) { page ->
        found(page)
        prunePicks()
    }
    val users = Pager(api, serializer<BrowsePage<UserRow>>(), 60, onPage = ::found)
    val artists = Pager(api, serializer<BrowsePage<ArtistRow>>(), 60, onPage = ::found)

    /** Tracks picked (long press in Tracks), by their key. */
    val picked = mutableStateMapOf<String, TrackRow>()
    var picking by mutableStateOf(false)
        private set

    private var loadJob: Job? = null
    private var allGen = 0

    /** `public`, `unsigned`, then the groups whose records the node holds (joined, or removed and not left). */
    val sourceKeys: List<String>
        get() = listOf("public", "unsigned") + sourceGroups().map { it.id }

    fun sourceGroups(): List<GroupSummary> =
        LibState.status.value.groups.filter { it.state == "joined" || it.state == "removed" }

    val filtered: Boolean get() = filters.filtered(sourceKeys)

    /** The search and filters as the API takes them (no kind, no page). */
    fun baseParams(): List<Pair<String, String>> {
        val p = browseParams(filters, sort, desc, sourceKeys, formats).toMutableList()
        val q = query.trim()
        if (q.isNotEmpty()) p.add(0, "q" to q)
        return p
    }

    val none: Boolean get() = matchesNothing(baseParams())

    fun changeQuery(q: String) {
        if (q == query) return
        query = q
        reload(debounce = true)
    }

    fun showCategory(c: Category) {
        val to = if (c == category) Category.All else c
        if (to == category) return
        category = to
        endPicking()
        if (to != Category.Tracks && (sort == Sort.Release || sort == Sort.Length)) sort = Sort.Relevance
        reload()
    }

    fun changeFilters(f: LibFilters) {
        if (f == filters) return
        filters = f
        prefs?.save(f)
        reload()
    }

    fun resetFilters() = changeFilters(LibFilters())

    fun changeSort(s: Sort) {
        if (s == sort) return
        sort = s
        reload()
    }

    fun changeDesc(d: Boolean) {
        if (d == desc) return
        desc = d
        reload()
    }

    private fun found(v: BrowsePage<*>) {
        reading = v.reading
        formats = offeredFormats(v.formats, filters.formatsOff)
    }

    private fun pager(c: Category): Pager<*>? = when (c) {
        Category.All -> null
        Category.Releases -> releases
        Category.Tracks -> tracks
        Category.Users -> users
        Category.Artists -> artists
    }

    /** Asks again from the start (the search, chip, filters or sort changed). */
    fun reload(debounce: Boolean = false) {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            if (debounce) delay(250)
            load()
        }
    }

    private suspend fun load() {
        val base = baseParams()
        val nothing = matchesNothing(base)
        val c = category
        if (c == Category.All) {
            val g = ++allGen
            all = null
            allError = null
            if (nothing) {
                allLoading = false
                return
            }
            allLoading = true
            val r = api.get<BrowseAll>(withQuery("/api/browse", listOf("kind" to "all", "limit" to "24") + base))
            if (g != allGen) return
            allLoading = false
            when (r) {
                is ApiResult.Ok -> {
                    all = r.value
                    reading = r.value.reading
                    formats = offeredFormats(r.value.formats, filters.formatsOff)
                }
                is ApiResult.Failure -> allError = r.message
            }
        } else {
            val p = pager(c) ?: return
            p.reset(if (nothing) null else withQuery("/api/browse", listOf("kind" to c.kind) + base))
            if (c == Category.Tracks) prunePicks()
        }
    }

    /** Reads what is shown again in place (the library changed). */
    fun refresh() {
        if (loadJob?.isActive == true) return
        viewModelScope.launch {
            val c = category
            if (c == Category.All) {
                if (none) return@launch
                val g = allGen
                val r = api.get<BrowseAll>(withQuery("/api/browse", listOf("kind" to "all", "limit" to "24") + baseParams()))
                if (g != allGen || r !is ApiResult.Ok) return@launch
                if (r.value != all) all = r.value
                allError = null
                reading = r.value.reading
                formats = offeredFormats(r.value.formats, filters.formatsOff)
            } else {
                pager(c)?.refresh()
            }
        }
    }

    /** Reads the next page of the category shown. */
    fun more() {
        val p = pager(category) ?: return
        if (p.loading || !p.hasMore) return
        viewModelScope.launch { p.more() }
    }

    /** First load. */
    private var started = false

    /** Loads the first time; false when it had (the caller refreshes instead). */
    fun start(): Boolean {
        if (started) return false
        started = true
        reload()
        return true
    }

    // ---- Picking tracks ----

    fun startPicking(t: TrackRow?) {
        picking = true
        if (t != null && !t.held) picked[t.key] = t
    }

    fun togglePick(t: TrackRow) {
        if (t.held) return
        if (picked.remove(t.key) == null) picked[t.key] = t
    }

    fun pickAll(on: Boolean) {
        if (!on) {
            picked.clear()
            return
        }
        for (t in tracks.items) if (!t.held) picked[t.key] = t
    }

    fun endPicking() {
        picking = false
        picked.clear()
    }

    /** The picked tracks in list order. */
    fun pickedInOrder(): List<TrackRow> = tracks.items.filter { it.key in picked }

    /** Drops the picks the list no longer shows, or shows held (read again, or for another search). */
    private fun prunePicks() {
        if (picked.isEmpty()) return
        val pickable = tracks.items.filterNot { it.held }.mapTo(HashSet()) { it.key }
        for (k in picked.keys.toList()) if (k !in pickable) picked.remove(k)
    }
}
