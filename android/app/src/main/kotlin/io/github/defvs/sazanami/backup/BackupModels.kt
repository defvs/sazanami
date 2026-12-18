package io.github.defvs.sazanami.backup

import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.nav.Route
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

// The answers of the backup routes (SPEC §10, Backups, Local API).

/** A copy the node made: when (Unix ms), where, how big, and whether the small files were left out. */
@Serializable
data class BackupMade(
    val time: Long = 0,
    val path: String = "",
    val size: Long = 0,
    @SerialName("blobs_left_out") val blobsLeftOut: Boolean = false,
)

/** The copy for Android's backup. */
@Serializable
data class SystemBackup(
    val path: String = "",
    val last: BackupMade? = null,
    val error: String? = null,
    val max: Long = 0,
)

/** `GET /api/backup`: the automatic copies' settings and what they did. */
@Serializable
data class BackupStatus(
    val auto: Boolean = false,
    val dir: String? = null,
    val keep: Long = 7,
    val last: BackupMade? = null,
    val error: String? = null,
    val copies: List<String> = emptyList(),
    val system: SystemBackup? = null,
)

/** `POST /api/backup/prefs`. */
@Serializable
data class PrefsBody(val platform: String, val prefs: JsonObject)

@Serializable
data class Added(val added: Long = 0, @SerialName("in_backup") val inBackup: Long = 0)

@Serializable
data class LimitsSet(val set: Long = 0, @SerialName("in_backup") val inBackup: Long = 0)

@Serializable
data class RestoredGroup(
    val id: String = "",
    val name: String = "",
    val role: String = "",
    val state: String = "",
    val added: Boolean = false,
    val folder: String? = null,
    val invites: Long = 0,
)

@Serializable
data class RestoredEntries(
    @SerialName("in_backup") val inBackup: Long = 0,
    val stored: Long = 0,
    val known: Long = 0,
    val invalid: Long = 0,
    val refused: Long = 0,
    val skipped: Long = 0,
)

@Serializable
data class RestoredBlobs(
    @SerialName("in_backup") val inBackup: Long = 0,
    val stored: Long = 0,
    @SerialName("left_out") val leftOut: Boolean = false,
)

/** Another identity of the backup: brought back as a join; `waiting` until its root key authorises [device]. */
@Serializable
data class RestoredIdentity(
    val key: String = "",
    val fp: String = "",
    val device: String = "",
    @SerialName("device_fp") val deviceFp: String = "",
    val state: String = "",
    val added: Boolean = false,
)

/** A setting of the backup not set here: its value, and why (`missing`: a folder not found here). */
@Serializable
data class SkippedSetting(val key: String = "", val value: JsonElement? = null, val why: String = "")

@Serializable
data class RestoredSettings(
    val applied: List<String> = emptyList(),
    val skipped: List<SkippedSetting> = emptyList(),
    val restart: List<String> = emptyList(),
)

/** A library folder of the backup: `added`, `kept`, `missing`, `failed` or `not_restored`. */
@Serializable
data class RestoredFolder(
    val path: String = "",
    val shared: Boolean = false,
    val groups: List<String> = emptyList(),
    val state: String = "",
)

@Serializable
data class RevokedDevice(
    val device: String = "",
    @SerialName("device_fp") val deviceFp: String = "",
    val entry: String? = null,
    val kept: Long = 0,
    val outcome: String = "",
)

/** What a restore did (`POST /api/backup/restore`'s answer, with `revoked` when the old install was revoked). */
@Serializable
data class RestoreReport(
    val identity: String = "",
    val fp: String = "",
    val made: Long = 0,
    val app: String = "",
    val platform: String = "",
    val follows: Added = Added(),
    val limits: LimitsSet = LimitsSet(),
    val groups: List<RestoredGroup> = emptyList(),
    val invites: Long = 0,
    val entries: RestoredEntries = RestoredEntries(),
    val blobs: RestoredBlobs = RestoredBlobs(),
    val identities: List<RestoredIdentity> = emptyList(),
    val settings: RestoredSettings? = null,
    val folders: List<RestoredFolder> = emptyList(),
    val prefs: JsonObject = JsonObject(emptyMap()),
    val revoked: List<RevokedDevice>? = null,
) {
    /** The folders the user picks again: those not found here (on a phone, every one: a grant does not come back). */
    val toPick: List<RestoredFolder> get() = folders.filter { it.state == "missing" || it.state == "failed" }

    /**
     * The folders of the backup's settings the user picks again (the download folder, the automatic copy's): those
     * not found here (on a phone, after a new install, every one).
     */
    val settingsToPick: List<SkippedSetting>
        get() = settings?.skipped.orEmpty().filter {
            it.key in PICKED_SETTINGS && it.why == "missing" && !(it.value as? JsonPrimitive)?.contentOrNull.isNullOrEmpty()
        }

    /**
     * The settings not set (each with why), less the folders to pick again ([settingsToPick], listed with the library
     * folders).
     */
    val notSet: List<SkippedSetting> get() = settings?.skipped.orEmpty() - settingsToPick.toSet()

    /**
     * The first start's steps after this restore. [named]: the profile has a name now; [follows]: how many are
     * followed now.
     */
    fun setupSteps(named: Boolean, follows: Int): SetupSteps {
        val again = toPick.isNotEmpty() || settingsToPick.isNotEmpty()
        return SetupSteps(
            name = !named,
            follow = follows == 0,
            music = again || folders.none { it.state == "added" || it.state == "kept" },
            pickAgain = again,
        )
    }

    /** The other identities that wait for their root key. */
    val waiting: List<RestoredIdentity> get() = identities.filter { it.state == "waiting" }

    /** The groups a folder picked again is shared with: those of the backup the node now has. */
    fun groupsFor(f: RestoredFolder): List<String> = f.groups.filter { id -> groups.any { it.id == id } }

    /** The report once [key]'s folder is picked again: it and [also] (set with it) count as set. */
    fun settingPicked(key: String, also: List<String> = emptyList()): RestoreReport {
        val s = settings ?: return this
        val done = s.skipped.filter { it.key == key || it.key in also }
        return copy(settings = s.copy(applied = s.applied + done.map { it.key }, skipped = s.skipped - done.toSet()))
    }

    companion object {
        /** The settings naming a folder the user picked (a grant does not come back with a new install). */
        val PICKED_SETTINGS = listOf("download_dir", "backup_dir")

        fun parse(text: String): RestoreReport = ApiJson.decodeFromString(serializer(), text)
    }
}

/**
 * Which of the first start's steps show after a restore: the name step unless the profile came back with a name, Follow
 * unless follows came back, the music folder unless library folders came back and none is to pick again (with folders
 * to pick again, [pickAgain]: the music step lists them). Permissions belong to this device: always shown.
 */
data class SetupSteps(
    val name: Boolean = true,
    val follow: Boolean = true,
    val music: Boolean = true,
    val pickAgain: Boolean = false,
) {
    fun shows(step: Route): Boolean = when (step) {
        Route.SetupName -> name
        Route.SetupFollow -> follow
        Route.SetupMusic -> music
        else -> true
    }

    /** The step after [from] (any other route: the first one) that shows; null after the last: the tabs. */
    fun after(from: Route): Route? = ORDER.drop(ORDER.indexOf(from) + 1).firstOrNull { shows(it) }

    companion object {
        /** The steps after the identity and the restore, in order (the music step goes on to Rips by itself). */
        val ORDER = listOf(Route.SetupName, Route.SetupPermissions, Route.SetupFollow, Route.SetupMusic)

        /** Every step: no restore. */
        val ALL = SetupSteps()
    }
}
