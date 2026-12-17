package io.github.defvs.sazanami.review

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** `GET /api/import/{id}`: an import and its draft (SPEC §10). */
@Serializable
data class ImportView(
    val id: Long = 0,
    val path: String = "",
    /** running, ready, failed, signed. */
    val state: String = "",
    val sharing: Sharing? = null,
    @SerialName("shared_with") val sharedWith: SharedWith? = null,
    val edit: Boolean = false,
    val supersedes: String? = null,
    val error: String? = null,
    val entry: String? = null,
    val files: List<ImportFile> = emptyList(),
    val release: ImportRelease? = null,
    val tracks: List<ImportTrack> = emptyList(),
    val findings: List<Finding> = emptyList(),
    /** The text files (logs, cue sheets, playlists): their lines, by path. */
    val texts: Map<String, List<String>> = emptyMap(),
    val blocked: Boolean = false,
    val dropped: List<String> = emptyList(),
) {
    val ready: Boolean get() = state == "ready"
    val running: Boolean get() = state == "running"
    val failed: Boolean get() = state == "failed"
    val signed: Boolean get() = state == "signed"
    val discs: Int get() = tracks.map { it.disc }.toSet().size
}

/** Where the import's files are, when it is not in a shared library folder. */
@Serializable
data class Sharing(val folder: String = "", val library: Boolean = false, val others: Int = 0)

/** Whom the library folder holding the import is shared with. */
@Serializable
data class SharedWith(val folder: String = "", val public: Boolean = false, val groups: List<String> = emptyList())

@Serializable
data class ImportFile(
    val path: String? = null,
    val role: String = "",
    val disc: Int? = null,
    val size: Long? = null,
    val blob: String? = null,
    val dropped: Boolean = false,
)

@Serializable
data class ImportRelease(
    val kind: String? = null,
    val folder: String? = null,
    val title: String? = null,
    val artist: String? = null,
    val date: String? = null,
    val label: String? = null,
    val catalog: String? = null,
    val event: String? = null,
    val comment: String? = null,
    val digital: Digital? = null,
    val files: List<ImportFile> = emptyList(),
) {
    /** A field's value as the review edits it ("" for none). */
    fun field(key: String): String = when (key) {
        "title" -> title
        "artist" -> artist
        "date" -> date
        "label" -> label
        "catalog" -> catalog
        "event" -> event
        "folder" -> folder
        "comment" -> comment
        "store" -> digital?.store
        else -> null
    }.orEmpty()
}

@Serializable
data class Digital(val store: String? = null, val url: String? = null)

@Serializable
data class ImportTrack(
    val disc: Int = 1,
    val n: Int = 0,
    val file: String? = null,
    @SerialName("pcm_id") val pcmId: String? = null,
    val rate: Int? = null,
    val bits: Int? = null,
    val frames: Long? = null,
    val crc32: String? = null,
) {
    val seconds: Double get() = if (rate != null && rate > 0) (frames ?: 0).toDouble() / rate else 0.0
}

@Serializable
data class Finding(
    /** info, highlight, warning, blocking. */
    val severity: String = "info",
    val kind: String? = null,
    val file: String? = null,
    val span: Span? = null,
    val message: String? = null,
) {
    val rank: Int get() = when (severity) {
        "blocking" -> 0
        "warning" -> 1
        "highlight" -> 2
        "info" -> 3
        else -> 4
    }
    val problem: Boolean get() = severity == "blocking" || severity == "warning"
}

@Serializable
data class Span(val line: Int = 0, val start: Int? = null, val end: Int? = null)

/** `GET /api/import/{id}/tags`: the tags of every audio file. */
@Serializable
data class TagsView(
    val files: List<TagFile> = emptyList(),
    @SerialName("write_tag_fixes") val writeTagFixes: Boolean = true,
)

@Serializable
data class TagFile(
    val path: String? = null,
    val disc: Int? = null,
    val n: Int? = null,
    val format: String? = null,
    val tags: List<Tag> = emptyList(),
    val writable: Boolean = true,
    val why: String? = null,
    val edited: Boolean = false,
    val image: Boolean = false,
    val tracks: List<TagTrack> = emptyList(),
) {
    fun value(name: String): String = tags.firstOrNull { it.name.uppercase() == name }?.value.orEmpty()
}

@Serializable
data class Tag(val name: String = "", val value: String = "")

@Serializable
data class TagTrack(val disc: Int = 1, val n: Int = 0)

/** `POST /api/import/{id}/tags`. */
@Serializable
data class TagsPost(val files: List<TagsPostFile> = emptyList(), val all: Tag? = null)

@Serializable
data class TagsPostFile(val path: String, val tags: List<Tag>)

/** `POST /api/import/{id}/edit`. */
@Serializable
data class EditPost(
    val drop: List<String>? = null,
    val undrop: List<String>? = null,
    val set: Map<String, String>? = null,
)

/** `POST /api/import/{id}/sign`. */
@Serializable
data class SignPost(val `as`: String? = null, val group: String? = null)

@Serializable
data class SignAnswer(
    val entry: String? = null,
    val version: String? = null,
    val rewritten: List<String> = emptyList(),
)

/** `POST /api/import`. */
@Serializable
data class ImportPost(val path: String? = null, val record: String? = null)

@Serializable
data class ImportStarted(val id: JsonElement? = null) {
    val key: String get() = (id as? JsonPrimitive)?.content.orEmpty()
}

/** `POST /api/library/add`. */
@Serializable
data class LibraryAdd(
    val path: String,
    val shared: Boolean,
    val groups: List<String>? = null,
    val scan: Boolean = true,
)

/** `GET /api/identities`. */
@Serializable
data class IdentitiesAnswer(val identities: List<Identity> = emptyList())

@Serializable
data class Identity(val key: String = "", val fp: String? = null, val name: String? = null, val main: Boolean = false)

/** `GET /api/groups`. */
@Serializable
data class GroupsView(val groups: List<GroupRow> = emptyList())

@Serializable
data class GroupRow(
    val id: String = "",
    val name: String = "",
    val state: String = "",
    val `as`: Person? = null,
    val folder: String? = null,
) {
    val joined: Boolean get() = state == "joined"
}

@Serializable
data class Person(val key: String? = null, val fp: String? = null, val name: String? = null) {
    /** As the desktop names a user: the name, the fingerprint's start in groups of four, the key's start. */
    val shown: String
        get() = name?.takeIf { it.isNotBlank() }
            ?: fp?.take(16)?.chunked(4)?.joinToString(" ")?.takeIf { it.isNotBlank() }
            ?: key.orEmpty().take(16)
}

/** `GET /api/show/{entry}`: the records, by entry. */
@Serializable
data class ShowAnswer(val records: Map<String, ShownRecord> = emptyMap())

@Serializable
data class ShownRecord(val author: Person? = null, val ts: Long? = null, val group: JsonElement? = null, val thumb: String? = null) {
    val groupId: String?
        get() = when (val g = group) {
            is JsonPrimitive -> g.content.takeIf { g.isString && it.isNotBlank() }
            is JsonObject -> (g["id"] as? JsonPrimitive)?.content
            else -> null
        }
}

/** `GET /api/library`: the library folders. */
@Serializable
data class LibraryView(val folders: List<LibFolder> = emptyList())

@Serializable
data class LibFolder(
    val path: String = "",
    val shared: Boolean = false,
    val groups: List<String> = emptyList(),
    val scanning: Scanning? = null,
    @SerialName("last_report") val lastReport: JsonElement? = null,
)

@Serializable
data class Scanning(val done: Long? = null, val seen: Long? = null)

/** `GET /api/import/candidates`: the rips and downloads in the library folders. */
@Serializable
data class CandidatesView(val candidates: List<Candidate> = emptyList())

@Serializable
data class Candidate(
    val path: String = "",
    val zip: Boolean = false,
    /** rip, store, plain. */
    val kind: String = "",
    val store: String? = null,
    val tracks: Int = 0,
    val logs: Int = 0,
    @SerialName("pcm_ids") val pcmIds: List<String> = emptyList(),
    val imported: Boolean = false,
    val records: List<JsonElement> = emptyList(),
)

/** `POST /api/lookup`. */
@Serializable
data class LookupPost(@SerialName("pcm_ids") val pcmIds: List<String>)

@Serializable
data class LookupAnswer(val records: List<LookupRecord> = emptyList())

@Serializable
data class LookupRecord(val author: Person? = null)
