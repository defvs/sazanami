package io.github.defvs.sazanami.nav

import androidx.navigation3.runtime.NavKey
import kotlinx.serialization.Serializable

/**
 * A screen of the app: a key on a back stack (Navigation 3), saved with the stack, so only small serializable
 * arguments (ids, names, links), never secrets (recovery words, passphrases) or big data.
 *
 * Cross-area routes are declared here, grouped by the area that owns the screen; each has a placeholder screen in
 * its owner's package until that owner builds it. Add routes only by appending to your own section; never rename
 * or remove one another area uses. Routes used inside one area only may live in that area's package (`Route` is
 * open for that).
 */
interface Route : NavKey {
    /** Shown without the navigation bar or rail (the player, the setup flow). */
    val fullScreen: Boolean get() = false

    /** The tab this route opens in when it comes from outside the app (a link, a notification); null: the current one. */
    val home: Tab? get() = null

    // ---- Tabs: each tab's first screen ---------------------------------------------------------------------

    /** The Library tab (library). */
    @Serializable data object Library : Route {
        override val home get() = Tab.Library
    }

    /** The Downloads tab (downloads). */
    @Serializable data object Downloads : Route {
        override val home get() = Tab.Downloads
    }

    /** The Settings tab: its index of panes (settings). */
    @Serializable data object Settings : Route {
        override val home get() = Tab.Settings
    }

    // ---- library (ui-lib) -----------------------------------------------------------------------------------

    /** A release's page. [id]: the release's entry id (hex), as the API gives it. */
    @Serializable data class Release(val id: String) : Route {
        override val home get() = Tab.Library
    }

    /** A release's files. */
    @Serializable data class ReleaseFiles(val id: String) : Route

    /** A release's versions (edits, other people's records of it). */
    @Serializable data class ReleaseVersions(val id: String) : Route

    /** A release's notes. */
    @Serializable data class ReleaseNotes(val id: String) : Route

    /** An artist's page. [name]: the artist as tagged. */
    @Serializable data class Artist(val name: String) : Route {
        override val home get() = Tab.Library
    }

    /** A user's page. [key]: their identity (`szn1…`). */
    @Serializable data class User(val key: String) : Route {
        override val home get() = Tab.Library
    }

    // ---- player (player) ------------------------------------------------------------------------------------

    /** The player, full screen (the mini player opens it). */
    @Serializable data object Player : Route {
        override val fullScreen get() = true
    }

    // ---- downloads and review (ui-dl) ----------------------------------------------------------------------

    /** A download or upload job's details. [id]: the job id. */
    @Serializable data class DownloadJob(val id: String) : Route {
        override val home get() = Tab.Downloads
    }

    /**
     * The download page of a release: what to download, where, how. [release]: its id (as `GET /api/release/{id}`
     * takes it); [tracks]: the pcm ids of the tracks to tick, empty for all.
     */
    @Serializable data class DownloadPage(val release: String, val tracks: List<String> = emptyList()) : Route {
        override val fullScreen get() = true
    }

    /** Import: pick a folder or a zip to add to the library. */
    @Serializable data object Import : Route

    /** The review of an import before it is signed: release, files, tags. [id]: the import id. */
    @Serializable data class Review(val id: String) : Route {
        override val home get() = Tab.Downloads
        override val fullScreen get() = true
    }

    /**
     * A text file (a rip log, a cue sheet, notes) of a release or an import. [hash]: its blob; [name]: its file name.
     * With [release] (its id) and [path] (the file's path in it), a file not held here is fetched from peers first.
     */
    @Serializable data class Text(
        val hash: String,
        val name: String,
        val release: String = "",
        val path: String = "",
    ) : Route {
        override val fullScreen get() = true
    }

    /**
     * The download page for tracks of several releases (a track list, search results): each [tracks] entry is a
     * release id and the pcm id of one of its tracks.
     */
    @Serializable data class DownloadTracks(val tracks: List<Pick>) : Route {
        @Serializable data class Pick(val release: String, val pcm: String)

        override val fullScreen get() = true
    }

    // ---- setup (ui-set; Permissions: platform; Rips: ui-dl) ---------------------------------------------------

    /** First start: create an identity, or set up with one. The gate opens it when the node has no identity. */
    @Serializable data object SetupStart : Route {
        override val fullScreen get() = true
    }

    /** A new identity: where its root key file goes, a passphrase. */
    @Serializable data object SetupNew : Route {
        override val fullScreen get() = true
    }

    /** The new identity's recovery words, shown once (the words stay in memory, never in the route). */
    @Serializable data object SetupWords : Route {
        override val fullScreen get() = true
    }

    /** I have an identity: from its recovery words or its root key file. */
    @Serializable data object SetupHave : Route {
        override val fullScreen get() = true
    }

    /** The node starting for the first time. */
    @Serializable data object SetupNode : Route {
        override val fullScreen get() = true
    }

    /** The name and picture others see. */
    @Serializable data object SetupName : Route {
        override val fullScreen get() = true
    }

    /** Permissions: notifications, background, battery, local network (platform). */
    @Serializable data object SetupPermissions : Route {
        override val fullScreen get() = true
    }

    /** Follow someone by link. */
    @Serializable data object SetupFollow : Route {
        override val fullScreen get() = true
    }

    /** Music folders to share. */
    @Serializable data object SetupMusic : Route {
        override val fullScreen get() = true
    }

    /** Rips found in the music folders, reviewed and signed (ui-dl). */
    @Serializable data object SetupRips : Route {
        override val fullScreen get() = true
    }

    // ---- settings (ui-set; Background and battery: platform) -------------------------------------------------

    /** Library folders. */
    @Serializable data object SettingsFolders : Route

    /** Following and trusts. */
    @Serializable data object SettingsFollows : Route

    /** Identity: this identity, its devices, its root key. */
    @Serializable data object SettingsIdentity : Route

    /** The name and picture others see. */
    @Serializable data object SettingsProfile : Route

    /** Add an identity to this node. */
    @Serializable data object SettingsAddIdentity : Route

    /** Revoke a device of this identity. */
    @Serializable data object SettingsRevoke : Route

    /** Node and app: network, storage, colours, the node itself. */
    @Serializable data object SettingsNode : Route

    /** Background and battery (platform). */
    @Serializable data object SettingsBackground : Route

    /** Follow by link (the Library menu, a shared link). [link]: prefilled, or empty. */
    @Serializable data class FollowLink(val link: String = "") : Route {
        override val home get() = Tab.Settings
    }

    // ---- groups (ui-set) ------------------------------------------------------------------------------------

    /** The groups this identity is in. */
    @Serializable data object Groups : Route

    /** A group's page. [id]: the group id. */
    @Serializable data class Group(val id: String) : Route {
        override val home get() = Tab.Settings
    }

    /** New group. */
    @Serializable data object GroupNew : Route

    /** Join a group by its invite. [link]: the invite link, prefilled from a deep link, or empty. */
    @Serializable data class GroupJoin(val link: String = "") : Route {
        override val home get() = Tab.Settings
    }

    /** Invite people to a group. */
    @Serializable data class GroupInvite(val id: String) : Route

    // ---- backup (backup) ------------------------------------------------------------------------------------

    /** Backup: save a backup, restore one, the automatic copy, the copy for Android's backup. */
    @Serializable data object SettingsBackup : Route

    /** First start: restore a backup, once the identity is back from its words or its root key file. */
    @Serializable data object SetupRestore : Route {
        override val fullScreen get() = true
    }
}
