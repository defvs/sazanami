package io.github.defvs.sazanami.settings

import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

// The API's answers and bodies the Settings screens use (SPEC §10). Every field optional or with a default: the
// daemon may omit one or add more.

// ---- Library folders ---------------------------------------------------------------------------------------------

@Serializable
data class LibraryAnswer(val folders: List<LibraryFolder> = emptyList())

@Serializable
data class LibraryFolder(
    val path: String = "",
    val shared: Boolean = false,
    /** The groups it is shared with (IDs). */
    val groups: List<String> = emptyList(),
    val tracks: Long = 0,
    val bytes: Long = 0,
    @SerialName("last_scan_ms") val lastScanMs: Long? = null,
    val scanning: ScanProgress? = null,
    @SerialName("watch_error") val watchError: String? = null,
)

@Serializable
data class ScanProgress(val done: Long = 0, val seen: Long = 0)

/** `POST /api/library/add`: a folder and whom it is shared with (`groups`: exactly these; null: as they are). */
@Serializable
data class LibraryAdd(
    val path: String,
    val shared: Boolean,
    val groups: List<String>? = null,
    val scan: Boolean = true,
)

@Serializable
data class PathBody(val path: String)

// ---- Follows -----------------------------------------------------------------------------------------------------

@Serializable
data class FollowsAnswer(
    val following: List<UserRow> = emptyList(),
    val trusted: List<UserRow> = emptyList(),
    val blocked: List<UserRow> = emptyList(),
    val own: OwnRegisters = OwnRegisters(),
)

@Serializable
data class UserRow(
    val key: String = "",
    val fp: String? = null,
    val name: String? = null,
    val avatar: String? = null,
    val records: Long = 0,
    val quota: Quota? = null,
    /** "relay_only": reached only through a relay ("Blocked by NAT"). */
    val reach: String? = null,
    /** Who trusts or blocks it (keys). */
    val by: List<String>? = null,
) {
    val display: String get() = Fmt.userName(name, fp, key)
}

@Serializable
data class OwnRegisters(
    val key: String = "",
    val trusts: List<UserRow> = emptyList(),
    val blocks: List<UserRow> = emptyList(),
)

@Serializable
data class Quota(
    /** ok, near, over. */
    val level: String = "ok",
    /** entries, blob_bytes, per_day. */
    val measure: String = "blob_bytes",
    val used: Long = 0,
    val of: Long = 0,
    /** A raised limit. */
    val custom: Boolean = false,
) {
    /** "120 MB of 500 MB", "40 of 100 entries a day", with " · over the limit" / " · near the limit". */
    fun text(): String {
        val base = when (measure) {
            "per_day" -> "${Fmt.count(used)} of ${Fmt.count(of)} entries a day"
            "entries" -> "${Fmt.count(used)} of ${Fmt.count(of)} entries"
            else -> "${Fmt.size(used)} of ${Fmt.size(of)}"
        }
        return base + when (level) {
            "over" -> " · over the limit"
            "near" -> " · near the limit"
            else -> ""
        }
    }
}

@Serializable
data class KeyBody(val key: String, @SerialName("as") val asKey: String? = null)

@Serializable
data class FollowBody(val key: String, val limit: String? = null)

@Serializable
data class OrderBody(val keys: List<String>)

@Serializable
data class FollowAnswer(val following: String = "")

/** Following and trusts' calls. */
object Follows {
    suspend fun follow(api: SznApi, key: String): ApiResult<FollowAnswer> =
        api.post<FollowAnswer, FollowBody>("/api/follow", FollowBody(key))

    suspend fun list(api: SznApi, asKey: String? = null): ApiResult<FollowsAnswer> =
        api.get("/api/follows" + asQuery(asKey))
}

/** `?as=<key>`, or nothing for the main identity. */
fun asQuery(asKey: String?): String = if (asKey.isNullOrEmpty()) "" else "?as=" + android.net.Uri.encode(asKey)

// ---- Identity ----------------------------------------------------------------------------------------------------

@Serializable
data class IdentitiesAnswer(val identities: List<IdentityRow> = emptyList())

@Serializable
data class IdentityRow(
    val key: String = "",
    val fp: String = "",
    val name: String? = null,
    val main: Boolean = false,
    val device: String? = null,
    @SerialName("device_fp") val deviceFp: String? = null,
    /** active, waiting, revoked. */
    val state: String = "active",
) {
    val display: String get() = Fmt.userName(name, fp, key)
}

/** `GET /api/key/{key}`, the parts the identity rows show. */
@Serializable
data class KeyInfo(val avatar: String? = null, val records: Long = 0, val name: String? = null)

@Serializable
data class DevicesAnswer(val identity: String = "", val devices: List<DeviceRow> = emptyList())

@Serializable
data class DeviceRow(
    val key: String = "",
    val fp: String = "",
    val label: String? = null,
    val added: Long? = null,
    @SerialName("this") val isThis: Boolean = false,
    val revoked: Boolean = false,
)

@Serializable
data class LinkAnswer(val link: String = "", val key: String = "", val fp: String = "", val name: String? = null)

@Serializable
data class Profile(val name: String? = null, val about: String? = null, val avatar: String? = null)

@Serializable
data class ProfileBody(
    val name: String? = null,
    val about: String? = null,
    /** A JPEG or PNG file's path; "" removes the picture; null keeps it. */
    val avatar: String? = null,
    @SerialName("as") val asKey: String? = null,
)

// ---- Node settings -----------------------------------------------------------------------------------------------

@Serializable
data class SettingsAnswer(
    val settings: JsonObject = JsonObject(emptyMap()),
    val defaults: JsonObject = JsonObject(emptyMap()),
    val restart: List<String> = emptyList(),
    val pending: List<String> = emptyList(),
    @SerialName("download_dir") val downloadDir: String? = null,
    @SerialName("download_dir_shared") val downloadDirShared: Boolean? = null,
    @SerialName("p2p_port") val p2pPort: JsonElement? = null,
)
