package io.github.defvs.sazanami.review

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonObject

/** The release fields the review edits, in the order it shows them (the store for a digital release only). */
val FIELD_KEYS = listOf("title", "artist", "date", "label", "catalog", "event", "folder")

/** Whether [path] is [root] or inside it. */
fun under(path: String, root: String): Boolean {
    val r = root.trimEnd('/')
    return path == r || path.startsWith("$r/")
}

/** The last part of a path. */
fun baseName(p: String): String = p.trimEnd('/').substringAfterLast('/')

/**
 * What the share box offers before signing: the text's parts and the `POST /api/library/add` body, or null.
 * [signFor]: "" for everyone, else a group's id; [holder]: the deepest library folder holding the import.
 * [picked]: the import is a ZIP picked alone, mounted only while the app runs: the folder to add is the one holding
 * it, which the user picks when signing (its path replaces the body's).
 */
data class ShareOffer(
    val kind: Kind,
    val folder: String,
    val others: Int,
    val group: String,
    val body: LibraryAdd,
    val picked: Boolean = false,
) {
    enum class Kind { ShareLibrary, AddLibrary, ShareLibraryGroup, AddGroup }
}

/** Where the storage layer mounts a document picked alone (docs/android/storage.md). */
private const val PICKED = "/szn-picked/"

fun shareOffer(v: ImportView?, signFor: String, groupName: String, holder: LibFolder?): ShareOffer? {
    if (v == null || !v.ready || v.edit) return null
    val s = v.sharing
    if (signFor.isEmpty()) {
        if (s == null) return null
        val body = LibraryAdd(s.folder, shared = true, scan = true)
        return if (s.library) ShareOffer(ShareOffer.Kind.ShareLibrary, s.folder, 0, "", body)
        else ShareOffer(ShareOffer.Kind.AddLibrary, s.folder, s.others, "", body, picked = s.folder.startsWith(PICKED))
    }
    // For a group: the group needs the folder shared with it to fetch the audio.
    if (v.sharedWith?.groups?.contains(signFor) == true) return null
    if (holder != null) {
        val body = LibraryAdd(holder.path, holder.shared, holder.groups + signFor, scan = true)
        return ShareOffer(ShareOffer.Kind.ShareLibraryGroup, holder.path, 0, groupName, body)
    }
    if (s == null || s.library) return null
    return ShareOffer(
        ShareOffer.Kind.AddGroup, s.folder, s.others, groupName, LibraryAdd(s.folder, false, listOf(signFor), true),
        picked = s.folder.startsWith(PICKED),
    )
}

/**
 * The review of an import before it is signed, as the desktop's review window has it: the node holds the draft
 * (`/api/import/{id}`); every change goes to it as it is made, one request at a time, and what it answers is shown.
 * Leaving the review leaves the import on the node (nothing is signed).
 */
class ReviewVm(private val api: SznApi, val id: String) : ViewModel() {
    var v by mutableStateOf<ImportView?>(null)
        private set
    var tv by mutableStateOf<TagsView?>(null)
        private set
    /** Edit: the record replaced. */
    var old by mutableStateOf<ShownRecord?>(null)
        private set
    var loadError by mutableStateOf("")
        private set
    var actError by mutableStateOf("")
    var signing by mutableStateOf(false)
        private set
    var signAs by mutableStateOf("")
    var signFor by mutableStateOf("")
    var shareChecked by mutableStateOf(true)
    var showPersonal by mutableStateOf(false)
    var identities by mutableStateOf<List<Identity>>(emptyList())
        private set
    var groups by mutableStateOf<List<GroupRow>>(emptyList())
        private set
    private var libFolders by mutableStateOf<List<LibFolder>>(emptyList())
    /** Field values typed and not sent yet, by key. */
    val pending = mutableStateMapOf<String, String>()

    /** Field values sent and not answered yet: the fields show them meanwhile. */
    private val sending = mutableStateMapOf<String, String>()
    /** The draft as it first became ready, for "Sign replacement" (which needs a change). */
    private var snap by mutableStateOf<String?>(null)
    private var readyOnce = false
    private val queue = Mutex()
    private var fieldJob: Job? = null

    init {
        viewModelScope.launch {
            (api.get<IdentitiesAnswer>("/api/identities") as? ApiResult.Ok)?.value?.identities?.let {
                identities = it
                if (signAs.isEmpty()) signAs = it.firstOrNull { i -> i.main }?.key ?: it.firstOrNull()?.key.orEmpty()
            }
            (api.get<GroupsView>("/api/groups") as? ApiResult.Ok)?.value?.groups?.let { groups = it }
        }
        viewModelScope.launch {
            // While the files are read (and a while when the node does not answer).
            var failures = 0
            while (true) {
                load()
                if (loadError.isNotEmpty()) failures++ else failures = 0
                if (v?.running != true && loadError.isEmpty() || failures >= 20) break
                delay(700)
            }
        }
    }

    val ready: Boolean get() = v?.ready == true
    val editing: Boolean get() = v?.edit == true
    val blocked: Boolean get() = v?.blocked == true
    val digital: Boolean get() = v?.release?.kind == "digital"
    val fieldKeys: List<String> get() = if (digital) FIELD_KEYS + "store" else FIELD_KEYS
    val joined: List<GroupRow> get() = groups.filter { it.joined }
    val hasGroups: Boolean get() = groups.isNotEmpty()
    fun groupName(id: String): String = groups.firstOrNull { it.id == id }?.name.orEmpty()

    /** The identity a record is signed as: a group's record as the node's identity in it. */
    val signingAs: String get() = if (signFor.isNotEmpty()) groups.firstOrNull { it.id == signFor }?.`as`?.key ?: signAs else signAs

    fun identityName(key: String): String {
        val i = identities.firstOrNull { it.key == key }
        return i?.name?.takeIf { it.isNotBlank() } ?: Person(i?.key ?: key, i?.fp, null).shown
    }

    val findings: List<Finding> get() = v?.findings.orEmpty().withIndex().sortedWith(compareBy({ it.value.rank }, { it.index })).map { it.value }
    val problems: List<Finding> get() = findings.filter { it.problem }
    val notes: List<Finding> get() = findings.filter { !it.problem && it.severity != "highlight" }

    /** "Things to check" (a user name or an e-mail address in a log or a tag): the same text in the same file once. */
    val personal: List<Finding>
        get() = findings.filter { it.severity == "highlight" }.distinctBy { (it.file ?: "") + "\n" + (it.message ?: "") }

    fun file(path: String?): ImportFile? = v?.files?.firstOrNull { it.path == path }
    fun hasText(path: String?): Boolean = path != null && v?.texts?.get(path) != null
    fun tagFile(path: String?): TagFile? = tv?.files?.firstOrNull { it.path == path }
    val writeFixes: Boolean get() = tv?.writeTagFixes != false

    fun fieldNow(key: String): String = pending[key] ?: sending[key] ?: v?.release?.field(key).orEmpty()

    /** The cover: the import's cover file, else the replaced record's. */
    val cover: String?
        get() = v?.release?.files?.firstOrNull { it.role == "cover" && !it.dropped && it.blob != null }?.blob ?: old?.thumb

    /** The library folder holding the import, the deepest. */
    private val holder: LibFolder?
        get() {
            val p = v?.path ?: return null
            return libFolders.filter { under(p, it.path) }.maxByOrNull { it.path.length }
        }

    val offer: ShareOffer? get() = shareOffer(v, signFor, groupName(signFor), holder)?.takeUnless { it.picked && zipLoose != null }

    /** A picked ZIP loose in a folder the picker cannot grant (`Download`): that folder, and no share box. */
    var zipLoose by mutableStateOf<String?>(null)

    /** The folder the user picked as holding a picked ZIP ([ShareOffer.picked]): the one the share box adds. */
    var shareAt by mutableStateOf<String?>(null)

    /** The groups the import's folder is shared with when it is not shared with everyone. */
    val folderGroups: List<String>
        get() = v?.sharedWith?.takeIf { !it.public }?.groups.orEmpty()

    val canDiscard: Boolean get() = ready && !editing && v?.sharing?.library == false
    val canSign: Boolean get() = ready && !signing && !blocked && (!editing || dirty)

    /** What "Sign replacement" compares: the fields, the dropped files and every file's tags. */
    private fun state(): String {
        val fields = (fieldKeys + "comment").joinToString("\u0001") { fieldNow(it) }
        val dropped = v?.dropped.orEmpty().sorted().joinToString("\u0001")
        val tags = tv?.files.orEmpty().joinToString("\u0002") { f ->
            f.path + "\u0001" + f.tags.filter { it.name.isNotBlank() }.joinToString("\u0001") { it.name + "=" + it.value }
        }
        return "$fields\u0003$dropped\u0003$tags"
    }

    val dirty: Boolean get() = snap != null && ready && tv != null && state() != snap

    suspend fun load() {
        when (val r = api.get<ImportView>("/api/import/$id")) {
            is ApiResult.Ok -> took(r.value)
            is ApiResult.Failure -> loadError = r.message
        }
    }

    private fun took(x: ImportView) {
        loadError = ""
        v = x
        if (!x.ready || readyOnce) return
        readyOnce = true
        // Its tags (and in Edit the record replaced) are read once it is ready.
        viewModelScope.launch { loadTags(first = true) }
        if (x.edit && x.supersedes != null) {
            viewModelScope.launch {
                val s = (api.get<ShowAnswer>("/api/show/${x.supersedes}") as? ApiResult.Ok)?.value
                old = s?.records?.get(x.supersedes)
                old?.author?.key?.let { signAs = it }
                // A replacement is for whom the record was.
                old?.let { signFor = it.groupId.orEmpty() }
            }
        }
        shareChecked = (x.sharing?.others ?: 0) == 0
        // A release in a folder shared with one group only is signed for that group unless changed.
        if (!x.edit) {
            viewModelScope.launch {
                if (groups.isEmpty()) (api.get<GroupsView>("/api/groups") as? ApiResult.Ok)?.value?.groups?.let { groups = it }
                val sw = x.sharedWith
                signFor = if (sw != null && !sw.public && sw.groups.size == 1 && joined.any { it.id == sw.groups[0] }) sw.groups[0] else ""
                if (hasGroups) (api.get<LibraryView>("/api/library") as? ApiResult.Ok)?.value?.folders?.let { libFolders = it }
            }
        }
    }

    /** Reads the tags again (back from the tag editor) and the draft, whose fields and findings follow them. */
    fun refresh() {
        if (!readyOnce) return
        viewModelScope.launch {
            queue.withLock {
                loadTags(first = false)
                load()
            }
        }
    }

    private suspend fun loadTags(first: Boolean) {
        when (val r = api.get<TagsView>("/api/import/$id/tags")) {
            is ApiResult.Ok -> {
                tv = r.value
                if (first && snap == null) snap = state()
            }
            is ApiResult.Failure -> actError = r.message
        }
    }

    // ---- Changes, in order ----

    fun fieldEdited(key: String, text: String) {
        pending[key] = text
        fieldJob?.cancel()
        fieldJob = viewModelScope.launch {
            delay(700)
            flushFields()
        }
    }

    fun flushFields() {
        fieldJob?.cancel()
        if (pending.isEmpty()) return
        viewModelScope.launch { queue.withLock { postFields() } }
    }

    /** Sends what was typed now (before leaving the review). */
    suspend fun flushNow() {
        fieldJob?.cancel()
        if (pending.isNotEmpty()) queue.withLock { postFields() }
    }

    /** Sends the fields typed; false when the node refused them (they stay typed). */
    private suspend fun postFields(): Boolean {
        if (pending.isEmpty()) return true
        val set = pending.toMap()
        sending.putAll(set)
        set.keys.forEach { pending.remove(it) }
        try {
            return when (val r = api.post<ImportView, EditPost>("/api/import/$id/edit", EditPost(set = set))) {
                is ApiResult.Ok -> {
                    actError = ""
                    took(r.value)
                    true
                }
                is ApiResult.Failure -> {
                    actError = r.message
                    set.forEach { (k, t) -> if (k !in pending) pending[k] = t }
                    false
                }
            }
        } catch (e: CancellationException) {
            // Cut short: not known to be taken, so still typed.
            set.forEach { (k, t) -> if (k !in pending) pending[k] = t }
            throw e
        } finally {
            set.keys.forEach { sending.remove(it) }
        }
    }

    fun toggleDrop(path: String) {
        val f = file(path) ?: return
        if (f.role == "audio") return
        val body = if (f.dropped) EditPost(undrop = listOf(path)) else EditPost(drop = listOf(path))
        viewModelScope.launch {
            queue.withLock {
                when (val r = api.post<ImportView, EditPost>("/api/import/$id/edit", body)) {
                    is ApiResult.Ok -> {
                        actError = ""
                        took(r.value)
                    }
                    is ApiResult.Failure -> actError = r.message
                }
            }
        }
    }

    /** What signing answers: the message to show, and whether it is a warning (files keep their old tags). */
    data class Signed(val title: String, val replacement: Boolean, val kept: List<String>)

    /** Signs; shares the folder first when the box is ticked. Null when it failed ([actError] says why). */
    suspend fun sign(): Signed? {
        if (!canSign) return null
        fieldJob?.cancel()
        actError = ""
        val o = offer?.takeIf { shareChecked }
        val share = when {
            o == null -> null
            o.picked -> o.body.copy(path = shareAt ?: return null)
            else -> o.body
        }
        signing = true
        val editing = editing
        // An edit is signed as the author of the record it replaces; a record for a group as the node's identity in it.
        val body = SignPost(
            `as` = if (editing || signAs.isEmpty() || signFor.isNotEmpty()) null else signAs,
            group = signFor.ifEmpty { null },
        )
        try {
            return signLocked(body, share, editing)
        } finally {
            signing = false
        }
    }

    private suspend fun signLocked(body: SignPost, share: LibraryAdd?, editing: Boolean): Signed? =
        queue.withLock {
            if (!postFields()) return@withLock null
            val title = fieldNow("title").ifEmpty { v?.release?.title.orEmpty() }
            // The files whose fixes signing writes; one found then to take no tags is left as it is.
            val planned = if (!writeFixes) emptyList() else tv?.files.orEmpty().filter { it.path != null && it.edited && it.writable }.map { it.path!! }
            if (share != null) {
                val s = api.post<JsonObject, LibraryAdd>("/api/library/add", share)
                if (s is ApiResult.Failure) {
                    actError = s.message
                    return@withLock null
                }
            }
            when (val r = api.post<SignAnswer, SignPost>("/api/import/$id/sign", body)) {
                is ApiResult.Ok -> Signed(title, editing, planned.filter { it !in r.value.rewritten })
                is ApiResult.Failure -> {
                    actError = r.message
                    null
                }
            }
        }

    /** A signing that worked and that the screen has not shown yet ([signedShown]). */
    var signed by mutableStateOf<Signed?>(null)
        private set

    /**
     * [sign] in the view model's scope, which a rotation does not cut short (the screen's does): then [after], and
     * [signed] set for the screen to show it and leave.
     */
    fun signHere(after: suspend () -> Unit = {}) {
        if (signing) return
        viewModelScope.launch {
            val s = sign() ?: return@launch
            after()
            signed = s
        }
    }

    fun signedShown() {
        signed = null
        signedPlain = false
    }

    /** The setup's signing: no share question (the music folder's was asked), as the node's main identity. */
    suspend fun signPlain(): Boolean {
        if (!ready || signing || blocked) return false
        actError = ""
        signing = true
        try {
            return queue.withLock {
                when (val r = api.post<SignAnswer, SignPost>("/api/import/$id/sign", SignPost())) {
                    is ApiResult.Ok -> true
                    is ApiResult.Failure -> {
                        actError = r.message
                        false
                    }
                }
            }
        } finally {
            signing = false
        }
    }

    /** The setup's signing worked and the screen has not moved on yet ([signedShown]). */
    var signedPlain by mutableStateOf(false)
        private set

    /** [signPlain] in the view model's scope, as [signHere]. */
    fun signPlainHere() {
        if (signing) return
        viewModelScope.launch { if (signPlain()) signedPlain = true }
    }

    /** Sets fields at once (the setup's editor); false when the node refused them. */
    suspend fun save(set: Map<String, String>): Boolean = queue.withLock {
        when (val r = api.post<ImportView, EditPost>("/api/import/$id/edit", EditPost(set = set))) {
            is ApiResult.Ok -> {
                actError = ""
                took(r.value)
                true
            }
            is ApiResult.Failure -> {
                actError = r.message
                false
            }
        }
    }

    suspend fun discard(): Boolean = queue.withLock {
        when (val r = api.post<JsonObject>("/api/import/$id/discard")) {
            is ApiResult.Ok -> true
            is ApiResult.Failure -> {
                actError = r.message
                false
            }
        }
    }
}
