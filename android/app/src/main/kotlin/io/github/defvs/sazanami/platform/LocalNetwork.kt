package io.github.defvs.sazanami.platform

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.ContextCompat

/**
 * The local network permission (`ACCESS_LOCAL_NETWORK`, Android 17 for apps that target it): without it, the system
 * blocks connections to addresses of the local network (private ranges, link-local, multicast), so peers on the same
 * Wi-Fi are not found or reached. Before Android 17 there is nothing to ask: [applies] is false and [granted] true.
 */
object LocalNetwork {
    /** The permission's name (in `Manifest.permission` from API 37). */
    const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

    /** The first Android version that enforces it. */
    const val SDK = 37

    /** Whether the system asks for it on this phone for this app. */
    fun applies(context: Context): Boolean =
        Build.VERSION.SDK_INT >= SDK && context.applicationInfo.targetSdkVersion >= SDK

    /** Whether the app may use the local network. */
    fun granted(context: Context): Boolean = !applies(context) ||
        ContextCompat.checkSelfPermission(context, PERMISSION) == PackageManager.PERMISSION_GRANTED
}
