package io.github.defvs.sazanami.platform

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.PowerManager
import android.provider.Settings
import androidx.core.net.toUri

/**
 * Battery optimization: while it is on (the default), Android may stop background sharing in Doze and limits the
 * periodic sync. The app asks directly (`ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`): it is published on GitHub
 * and F-Droid only, where that request is allowed.
 */
object Battery {
    /** Whether the system optimizes the app's battery use (Doze, App Standby apply in full). */
    fun optimized(context: Context): Boolean =
        !context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    /** The system's question "Let Sazanami always run in the background?". */
    @SuppressLint("BatteryLife") // GitHub and F-Droid builds only (docs/android/platform.md).
    fun requestIntent(context: Context): Intent =
        Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, "package:${context.packageName}".toUri())

    /** The system's list of apps and their battery optimization (when the direct question is not offered). */
    fun settingsIntent(): Intent = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)

    /** The app's page in the system settings (a permission refused twice is changed there). */
    fun appSettingsIntent(context: Context): Intent =
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, "package:${context.packageName}".toUri())

    /** Starts the first of [intents] the phone has an activity for; false when none. */
    fun startFirst(context: Context, vararg intents: Intent): Boolean {
        for (i in intents) {
            try {
                context.startActivity(i)
                return true
            } catch (_: ActivityNotFoundException) {
                // Some builds drop the screen: try the next.
            }
        }
        return false
    }
}
