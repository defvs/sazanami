package io.github.defvs.sazanami.downloads

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

// The answers of the transfer routes (SPEC §10: Downloads, Uploads) and of the routes the download page reads, with
// only the fields the screens read. Every field optional: the daemon omits some and adds others over time.

/** `GET /api/downloads`. */
@Serializable
data class DownloadsAnswer(val downloads: List<Job> = emptyList())

/** A download job; `GET /api/downloads/{id}` adds [files], [peers] and [pieces]. */
@Serializable
data class Job(
    /** The job's id; null for an orphaned download (one the node lost the job of), which has [download] instead. */
    val id: Long? = null,
    val download: Long? = null,
    val title: String? = null,
    val record: String? = null,
    val version: String? = null,
    /** running, paused, rebuilding, done, failed, cancelled; orphaned for a download without a job. */
    val state: String = "",
    val size: Long? = null,
    @SerialName("bytes_done") val bytesDone: Long = 0,
    @SerialName("bytes_total") val bytesTotal: Long = 0,
    @SerialName("down_rate") val downRate: Double = 0.0,
    @SerialName("up_rate") val upRate: Double = 0.0,
    val uploaded: Long = 0,
    /** The peers that gave pieces (a count here; the detail's [peers] lists them). */
    @SerialName("peers") val peerCount: JsonElement? = null,
    @SerialName("eta_secs") val etaSecs: Double? = null,
    @SerialName("added_ms") val addedMs: Long? = null,
    @SerialName("started_ms") val startedMs: Long? = null,
    @SerialName("finished_ms") val finishedMs: Long? = null,
    /** release, or tracks when only some were asked for. */
    val what: String? = null,
    /** The tracks asked for ("disc.n"), empty for all. */
    val chosen: List<String> = emptyList(),
    /** Why a running download fetches nothing: no_peers, not_held, busy, not_answering, metered. */
    val waiting: String? = null,
    /** Where the files went, once written. */
    val output: String? = null,
    @SerialName("out_dir") val outDir: String? = null,
    /** A group's download: `{id, name}`. */
    val group: JsonElement? = null,
    val zip: Boolean = false,
    /** The name template; empty: the original layout. */
    val name: String? = null,
    val extras: String? = null,
    @SerialName("embed_cover") val embedCover: Boolean = false,
    val error: String? = null,
    val missing: List<String> = emptyList(),
    /** A count here; the detail's files are in [JobDetail]. */
    @SerialName("files") val fileCount: JsonElement? = null,
    @SerialName("tracks") val trackCount: Int? = null,
    @SerialName("pieces_done") val piecesDone: Long? = null,
    @SerialName("pieces_total") val piecesTotal: Long? = null,
) {
    /** The key the list and the details use: the job's id, else `o<download>`. */
    val key: String get() = id?.toString() ?: "o${download ?: 0}"

    /**
     * The peers that gave pieces: the list's count, or in a job's details (where `peers` lists the peers that sent
     * pieces and those fetching from this node) the listed peers that sent some, which is what the list counts.
     */
    val peers: Int
        get() = when (val p = peerCount) {
            is JsonPrimitive -> p.contentOrNull?.toIntOrNull() ?: 0
            is JsonArray -> p.count { ((it as? JsonObject)?.get("pieces") as? JsonPrimitive)?.longOrNull?.let { n -> n > 0 } == true }
            else -> 0
        }

    val groupName: String? get() = groupNameOf(group)
}

/** `GET /api/downloads/{id}`: the job with its files, peers and pieces. */
@Serializable
data class JobDetail(
    val id: Long? = null,
    val files: List<JobFile> = emptyList(),
    val peers: List<JobPeer> = emptyList(),
    val pieces: Pieces? = null,
)

@Serializable
data class JobFile(
    val path: String = "",
    val size: Long? = null,
    val done: Long = 0,
    /** waiting, arriving, held, written, missing. */
    val state: String = "",
)

@Serializable
data class JobPeer(
    val peer: String = "",
    val address: String? = null,
    val key: String? = null,
    val name: String? = null,
    val pieces: Long = 0,
    @SerialName("down_rate") val downRate: Double = 0.0,
    @SerialName("up_rate") val upRate: Double = 0.0,
    val sent: Long = 0,
    @SerialName("last_ms") val lastMs: Long? = null,
)

@Serializable
data class Pieces(
    /** The piece size in bytes. */
    val size: Long = 0,
    val total: Long = 0,
    val held: Long = 0,
    /** One letter per piece: H held, A arriving, M missing. */
    val map: String = "",
)

/** `GET /api/uploads`. */
@Serializable
data class UploadsAnswer(val uploads: List<Upload> = emptyList())

@Serializable
data class Upload(
    val id: String = "",
    val version: String? = null,
    val release: UploadRelease? = null,
    /** release, or tracks. */
    val what: String? = null,
    val tracks: Int? = null,
    val files: Int? = null,
    val size: Long? = null,
    val sent: Long = 0,
    @SerialName("up_rate") val upRate: Double = 0.0,
    /** uploading, idle. */
    val state: String = "",
    val peers: List<JobPeer> = emptyList(),
    @SerialName("started_ms") val startedMs: Long? = null,
    @SerialName("last_ms") val lastMs: Long? = null,
)

@Serializable
data class UploadRelease(val id: String? = null, val title: String? = null, val artist: String? = null)

/** `GET /api/status`, the transfer part. */
@Serializable
data class TransferStatus(
    @SerialName("down_rate") val downRate: Double = 0.0,
    @SerialName("up_rate") val upRate: Double = 0.0,
    val net: TransferNet? = null,
    @SerialName("download_dir") val downloadDir: String? = null,
)

@Serializable
data class TransferNet(val connected: Int = 0)

/** `GET /api/settings`. */
@Serializable
data class SettingsAnswer(val settings: DownloadSettings = DownloadSettings())

@Serializable
data class DownloadSettings(
    @SerialName("download_dir") val downloadDir: String? = null,
    @SerialName("download_name") val downloadName: String? = null,
    @SerialName("download_extras") val downloadExtras: String? = null,
    @SerialName("download_embed_cover") val downloadEmbedCover: Boolean = false,
    @SerialName("download_apply_corrections") val downloadApplyCorrections: Boolean = false,
    @SerialName("write_tag_fixes") val writeTagFixes: Boolean = true,
)

/** `GET /api/release/{id}`, what the download page and the text viewer read. */
@Serializable
data class ReleaseAnswer(
    val id: String = "",
    val version: String? = null,
    val record: String? = null,
    val title: String? = null,
    val artist: String? = null,
    val kind: String? = null,
    val format: String? = null,
    val size: Long? = null,
    val thumb: String? = null,
    val tracks: Int? = null,
    val discs: List<ReleaseDisc> = emptyList(),
    val files: List<ReleaseFile> = emptyList(),
    val corrections: List<Correction> = emptyList(),
    /** A group's record: `{id, name}` or an id. */
    val group: JsonElement? = null,
) {
    val allTracks: List<ReleaseTrack> get() = discs.flatMap { it.tracks }
    val groupName: String? get() = groupNameOf(group)
    val groupId: String? get() = groupIdOf(group)
}

@Serializable
data class ReleaseDisc(val n: Int = 1, val tracks: List<ReleaseTrack> = emptyList())

@Serializable
data class ReleaseTrack(
    @SerialName("pcm_id") val pcmId: String = "",
    val n: Int = 0,
    val disc: Int = 1,
    val title: String? = null,
    val artist: String? = null,
    val seconds: Double? = null,
    val size: Long? = null,
)

@Serializable
data class ReleaseFile(
    val path: String = "",
    val role: String = "",
    val blob: String? = null,
    val held: Boolean = false,
    val size: Long? = null,
)

@Serializable
data class Correction(
    val field: String = "",
    val track: CorrectionTrack? = null,
    val current: String? = null,
    val suggested: String? = null,
    val by: CorrectionBy? = null,
)

@Serializable
data class CorrectionTrack(val disc: Int = 1, val n: Int = 0)

@Serializable
data class CorrectionBy(val key: String? = null, val name: String? = null, val fp: String? = null)

/** `POST /api/name`: the example path of a template, or why the node refuses it. */
@Serializable
data class NameAnswer(val example: String? = null, val folder: String? = null, val error: String? = null)

@Serializable
data class NameAsk(
    val target: String,
    val record: String? = null,
    val template: String,
    val tracks: List<String>,
    val zip: Boolean,
)

/** `POST /api/get`. */
@Serializable
data class GetAsk(
    val target: String,
    val record: String? = null,
    val to: String? = null,
    val zip: Boolean = false,
    val tracks: List<String>? = null,
    val name: String? = null,
    val extras: String? = null,
    @SerialName("embed_cover") val embedCover: Boolean? = null,
    @SerialName("apply_corrections") val applyCorrections: Boolean = false,
)

/** `GET /api/text/{hash}`. */
@Serializable
data class TextAnswer(val text: String = "", val size: Long? = null, val lossy: Boolean = false)

/** `POST /api/files/fetch`. */
@Serializable
data class FetchAsk(val record: String, val paths: List<String>)

@Serializable
data class FetchAnswer(val files: List<ReleaseFile> = emptyList())

/** The name of a group reference: `{id, name}`, else null. */
fun groupNameOf(e: JsonElement?): String? = (e as? JsonObject)?.get("name")?.jsonPrimitive?.contentOrNull
    ?.takeIf { it.isNotBlank() }

/** The id of a group reference: `{id, name}` or an id. */
fun groupIdOf(e: JsonElement?): String? = when (e) {
    is JsonObject -> e["id"]?.jsonPrimitive?.contentOrNull
    is JsonPrimitive -> e.contentOrNull
    else -> null
}?.takeIf { it.isNotBlank() }
