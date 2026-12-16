package io.github.defvs.sazanami.platform

import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * The platform's choices, kept in the app's preferences (not the node's settings: they are about this phone, not
 * the node): background sharing (off by default), whether the first-Back offer and the Permissions step were shown.
 */
class PlatformPrefs(context: Context) {
    private val prefs: SharedPreferences = context.getSharedPreferences("platform", Context.MODE_PRIVATE)
    private val keep = MutableStateFlow(prefs.getBoolean(KEY_KEEP, false))

    /** "Keep sharing in the background": the node runs under a foreground service when the app is not on screen. */
    val keepSharing: StateFlow<Boolean> = keep.asStateFlow()

    fun setKeepSharing(on: Boolean) {
        prefs.edit { putBoolean(KEY_KEEP, on) }
        keep.value = on
    }

    /** Whether the offer of background sharing was made, the first time Back left the app. */
    var backOfferShown: Boolean
        get() = prefs.getBoolean(KEY_BACK_OFFER, false)
        set(v) = prefs.edit { putBoolean(KEY_BACK_OFFER, v) }

    /** Whether the user went through the Permissions step of the first start. */
    var permissionsStepDone: Boolean
        get() = prefs.getBoolean(KEY_PERMS, false)
        set(v) = prefs.edit { putBoolean(KEY_PERMS, v) }

    /** Whether the user was asked for the local network permission (a second "Allow" then opens the app's settings). */
    var lanAsked: Boolean
        get() = prefs.getBoolean(KEY_LAN_ASKED, false)
        set(v) = prefs.edit { putBoolean(KEY_LAN_ASKED, v) }

    /** Whether the user was asked for notifications (a second "Allow" then opens the app's settings). */
    var notificationsAsked: Boolean
        get() = prefs.getBoolean(KEY_NOTIF_ASKED, false)
        set(v) = prefs.edit { putBoolean(KEY_NOTIF_ASKED, v) }

    /** The node's "Share and download on Wi-Fi only" as last seen (the sync job's network follows it). */
    var wifiOnly: Boolean
        get() = prefs.getBoolean(KEY_WIFI_ONLY, true)
        set(v) = prefs.edit { putBoolean(KEY_WIFI_ONLY, v) }

    private companion object {
        const val KEY_KEEP = "keep_sharing"
        const val KEY_BACK_OFFER = "back_offer_shown"
        const val KEY_PERMS = "permissions_step_done"
        const val KEY_LAN_ASKED = "lan_asked"
        const val KEY_NOTIF_ASKED = "notifications_asked"
        const val KEY_WIFI_ONLY = "wifi_only"
    }
}
