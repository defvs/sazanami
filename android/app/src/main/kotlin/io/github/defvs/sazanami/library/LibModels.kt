package io.github.defvs.sazanami.library

import androidx.compose.runtime.Immutable
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

// The library routes' answers (SPEC §10, Library browsing), the fields the screens use. Every field has a default:
// the daemon omits nulls and adds fields over time.

/** A group named on a row (`[{id, name}]`). */
@Immutable
@Serializable
data class GroupRef(val id: String = "", val name: String? = null)

/** A release row. */
@Immutable
@Serializable
data class ReleaseRow(
    val id: String = "",
    val version: String? = null,
    val record: String? = null,
    val title: String = "",
    val artist: String = "",
    /** The artists [artist] credits, as `GET /api/artist` takes them. */
    val credits: List<String> = emptyList(),
    val kind: String? = null,
    val date: String? = null,
    val year: Int? = null,
    val label: String? = null,
    val catalog: String? = null,
    val bits: Int? = null,
    val rate: Int? = null,
    val format: String? = null,
    val discs: Int = 0,
    val tracks: Int = 0,
    @SerialName("held_tracks") val heldTracks: Int = 0,
    val seconds: Double = 0.0,
    val size: Long = 0,
    /** `net`, `local`, `shared`, `unshared` or `own`. */
    @SerialName("class") val cls: String = "",
    val thumb: String? = null,
    val signer: UserRow? = null,
    val records: Int = 0,
    val groups: List<GroupRef> = emptyList(),
    val path: String? = null,
    @SerialName("added_ms") val addedMs: Long? = null,
)

/** The release a track row belongs to. */
@Immutable
@Serializable
data class ShortRelease(
    val id: String = "",
    val title: String = "",
    val artist: String = "",
    val year: Int? = null,
)

/** A track row. */
@Immutable
@Serializable
data class TrackRow(
    @SerialName("pcm_id") val pcmId: String = "",
    val disc: Int = 1,
    val n: Int = 0,
    val title: String? = null,
    val artist: String = "",
    val credits: List<String> = emptyList(),
    val seconds: Double = 0.0,
    val size: Long = 0,
    val held: Boolean = false,
    @SerialName("class") val cls: String = "",
    val thumb: String? = null,
    val groups: List<GroupRef> = emptyList(),
    val release: ShortRelease = ShortRelease(),
) {
    /** The key of a row in a list (a track can be on several releases, and a release can hold the same audio twice). */
    val key: String get() = "$pcmId/${release.id}/$disc/$n"
}

/** A user row (also an author, a signer). */
@Immutable
@Serializable
data class UserRow(
    val key: String = "",
    val fp: String? = null,
    val name: String? = null,
    val avatar: String? = null,
    /** `own`, `followed`, `trusted`, `blocked` or `other`. */
    @SerialName("class") val cls: String = "",
    val priority: Int? = null,
    val records: Int = 0,
    val groups: List<GroupRef> = emptyList(),
)

/** An artist row. */
@Immutable
@Serializable
data class ArtistRow(
    val name: String = "",
    val releases: Int = 0,
    val appears: Int = 0,
    val tracks: Int = 0,
    val seconds: Double = 0.0,
    val year: Int? = null,
    val covers: List<String> = emptyList(),
)

/** One list of `kind=all`. */
@Serializable
data class Part<T>(val items: List<T> = emptyList(), val total: Int = 0)

/** `GET /api/browse?kind=all`. [best] rows have a `kind` (`release`, `artist`, `user`, `track`). */
@Serializable
data class BrowseAll(
    val best: List<JsonObject> = emptyList(),
    val releases: Part<ReleaseRow> = Part(),
    val tracks: Part<TrackRow> = Part(),
    val users: Part<UserRow> = Part(),
    val artists: Part<ArtistRow> = Part(),
    val formats: List<String> = emptyList(),
    val reading: Boolean = false,
)

/** `GET /api/browse?kind=<one>`: a page. */
@Serializable
data class BrowsePage<T>(
    val items: List<T> = emptyList(),
    val total: Int = 0,
    val next: Int? = null,
    val formats: List<String> = emptyList(),
    val reading: Boolean = false,
)

/** The parts of `GET /api/status` the library follows. */
@Serializable
data class LibStatus(
    val identity: String = "",
    /** Changes whenever the library routes' answers may have changed. */
    val catalog: String? = null,
    val net: LibNet? = null,
    /** The node's groups, with their state. */
    val groups: List<GroupSummary> = emptyList(),
)

@Serializable
data class LibNet(val running: Boolean = false, val connected: Int = 0, val syncing: Boolean = false)

/** `POST /api/sync`. */
@Serializable
data class SyncAnswer(val peers: List<JsonElement> = emptyList(), val stored: Int = 0)

/** A summary of `GET /api/groups`. */
@Immutable
@Serializable
data class GroupSummary(
    val id: String = "",
    val name: String = "",
    /** `joining`, `joined`, `refused`, `removed`, … */
    val state: String = "",
)

@Serializable
data class GroupsAnswer(val groups: List<GroupSummary> = emptyList())

// ---- The release page ----------------------------------------------------------------------------------------------

@Immutable
@Serializable
data class Folder(val path: String = "", val shared: Boolean = false, val groups: List<GroupRef> = emptyList())

@Immutable
@Serializable
data class Reach(val public: Boolean = false, val groups: List<GroupRef> = emptyList())

@Immutable
@Serializable
data class Store(val store: String? = null, val url: String? = null)

@Immutable
@Serializable
data class LogFacts(val score: Int? = null, val accuraterip: Boolean? = null)

@Immutable
@Serializable
data class Disc(val n: Int = 1, val title: String? = null, val tracks: List<TrackRow> = emptyList())

@Immutable
@Serializable
data class FileRow(
    val path: String = "",
    val role: String = "",
    val size: Long = 0,
    val blob: String? = null,
    val held: Boolean = false,
)

@Immutable
@Serializable
data class VersionRow(
    /** The release this record shows, when it is another master. */
    val id: String? = null,
    val record: String? = null,
    val version: String? = null,
    val title: String = "",
    val artist: String = "",
    val kind: String? = null,
    val date: String? = null,
    val signer: UserRow? = null,
    @SerialName("class") val cls: String = "",
    val current: Boolean = false,
    @SerialName("signed_ms") val signedMs: Long? = null,
    val log: LogFacts? = null,
    val group: GroupRef? = null,
)

/** A note on a release (as `show` gives them, with `retractable`). */
@Immutable
@Serializable
data class Note(
    val id: String = "",
    val kind: String = "",
    val text: String? = null,
    val fields: Map<String, String> = emptyMap(),
    val ts: Long = 0,
    val author: UserRow? = null,
    val group: GroupRef? = null,
    val applied: Boolean = false,
    val retractable: Boolean = false,
)

@Immutable
@Serializable
data class TrackPlace(@SerialName("pcm_id") val pcmId: String = "", val disc: Int = 1, val n: Int = 0)

@Immutable
@Serializable
data class Correction(
    val field: String = "",
    val track: TrackPlace? = null,
    val current: String? = null,
    val suggested: String? = null,
    val by: UserRow? = null,
)

/** A download job, as `GET /api/downloads` and `GET /api/downloads/{id}` give it. */
@Immutable
@Serializable
data class Job(
    val id: String = "",
    val state: String? = null,
    val paused: Boolean = false,
    @SerialName("bytes_done") val bytesDone: Long = 0,
    @SerialName("bytes_total") val bytesTotal: Long = 0,
    @SerialName("down_rate") val downRate: Double = 0.0,
    val waiting: String? = null,
    val group: GroupRef? = null,
) {
    /** `running`, `paused`, `rebuilding`, `done`, `failed`, `cancelled`. */
    val phase: String get() = state ?: if (paused) "paused" else "running"
    val live: Boolean get() = phase == "running" || phase == "paused" || phase == "rebuilding"
}

/** `GET /api/release/{id}`. */
@Immutable
@Serializable
data class ReleasePage(
    val id: String = "",
    val version: String? = null,
    val record: String? = null,
    val title: String = "",
    val artist: String = "",
    val credits: List<String> = emptyList(),
    val kind: String? = null,
    val date: String? = null,
    val year: Int? = null,
    val label: String? = null,
    val catalog: String? = null,
    val event: String? = null,
    val bits: Int? = null,
    val rate: Int? = null,
    val discs: List<Disc> = emptyList(),
    val tracks: Int = 0,
    val seconds: Double = 0.0,
    @SerialName("class") val cls: String = "",
    val thumb: String? = null,
    val signer: UserRow? = null,
    val records: Int = 0,
    val groups: List<GroupRef> = emptyList(),
    val group: GroupRef? = null,
    val path: String? = null,
    @SerialName("signed_ms") val signedMs: Long? = null,
    val folder: Folder? = null,
    val reach: Reach? = null,
    val store: Store? = null,
    val log: LogFacts? = null,
    val files: List<FileRow> = emptyList(),
    val versions: List<VersionRow> = emptyList(),
    @SerialName("also_on") val alsoOn: List<ReleaseRow> = emptyList(),
    @SerialName("more_by") val moreBy: List<ReleaseRow> = emptyList(),
    val notes: List<Note> = emptyList(),
    val corrections: List<Correction> = emptyList(),
    val job: Job? = null,
    @SerialName("can_edit") val canEdit: Boolean = false,
    @SerialName("can_sign") val canSign: Boolean = false,
) {
    /** Every track in order, each with this release (the player, the menus). */
    val allTracks: List<TrackRow>
        get() {
            val rel = ShortRelease(id = id, title = title, artist = artist, year = year)
            return discs.flatMap { d ->
                d.tracks.map { t ->
                    t.copy(
                        release = if (t.release.id.isEmpty()) rel else t.release,
                        cls = t.cls.ifEmpty { cls },
                        thumb = t.thumb ?: thumb,
                        groups = t.groups.ifEmpty { groups },
                    )
                }
            }
        }

    /** The release as a row (the menus, the player). */
    fun asRow(): ReleaseRow = ReleaseRow(
        id = id, version = version, record = record, title = title, artist = artist, credits = credits, kind = kind,
        date = date, year = year, cls = cls, thumb = thumb, signer = signer, groups = groups, path = path,
        tracks = tracks, seconds = seconds,
    )
}

/** `GET /api/artist`. */
@Immutable
@Serializable
data class ArtistPage(
    val name: String = "",
    val seconds: Double = 0.0,
    val covers: List<String> = emptyList(),
    val releases: List<ReleaseRow> = emptyList(),
    val appears: List<ReleaseRow> = emptyList(),
    val tracks: BrowsePage<TrackRow> = BrowsePage(),
)

/** A feed's use of its limit (`quota` of `GET /api/key/{key}`). */
@Immutable
@Serializable
data class Quota(val measure: String? = null, val used: Long = 0, val of: Long = 0, val level: String = "ok")

/** `GET /api/key/{key}`. */
@Immutable
@Serializable
data class KeyInfo(
    val key: String = "",
    val fp: String? = null,
    @SerialName("class") val cls: String = "",
    val name: String? = null,
    val priority: Int? = null,
    val about: String? = null,
    val avatar: String? = null,
    val link: String? = null,
    val local: Boolean = false,
    val followed: Boolean = false,
    @SerialName("you_trust") val youTrust: Boolean = false,
    @SerialName("you_block") val youBlock: Boolean = false,
    val trusts: List<UserRow> = emptyList(),
    val blocks: List<UserRow> = emptyList(),
    @SerialName("trusted_by") val trustedBy: List<UserRow> = emptyList(),
    @SerialName("blocked_by") val blockedBy: List<UserRow> = emptyList(),
    val records: Int = 0,
    val quota: Quota? = null,
    val groups: List<GroupRef> = emptyList(),
) {
    fun asRow(): UserRow = UserRow(key = key, fp = fp, name = name, avatar = avatar, cls = cls, priority = priority,
        records = records, groups = groups)
}

/** `POST /api/import`: the review's id. */
@Serializable
data class ImportAnswer(val id: JsonElement? = null)
