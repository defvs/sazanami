package io.github.defvs.sazanami.theme

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.core.content.edit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Light, dark, or as the system says. */
enum class ThemeMode { System, Light, Dark }

/** The app's look: [mode], and [dynamic] colour (from the wallpaper, Android 12 and later) or the logo's blue. */
data class ThemeChoice(val mode: ThemeMode = ThemeMode.System, val dynamic: Boolean = true)

/**
 * The look the user chose, kept in the app's preferences (the settings' Colours row writes it). Debug builds can
 * also set it from an intent, for screenshots (see docs/ANDROID.md).
 */
class ThemePrefs(context: Context) {
    private val prefs: SharedPreferences = context.getSharedPreferences("theme", Context.MODE_PRIVATE)
    private val state = MutableStateFlow(read())

    /** The choice now, and each change. */
    val choice: StateFlow<ThemeChoice> = state.asStateFlow()

    fun setMode(mode: ThemeMode) = write(state.value.copy(mode = mode))

    fun setDynamic(dynamic: Boolean) = write(state.value.copy(dynamic = dynamic))

    private fun write(c: ThemeChoice) {
        prefs.edit {
            putString(KEY_MODE, c.mode.name)
            putBoolean(KEY_DYNAMIC, c.dynamic)
        }
        state.value = c
    }

    private fun read() = ThemeChoice(
        mode = prefs.getString(KEY_MODE, null)?.let { m -> ThemeMode.entries.firstOrNull { it.name == m } }
            ?: ThemeMode.System,
        dynamic = prefs.getBoolean(KEY_DYNAMIC, true),
    )

    companion object {
        private const val KEY_MODE = "mode"
        private const val KEY_DYNAMIC = "dynamic"

        /** Whether this phone has dynamic colour at all. */
        val dynamicAvailable: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
    }
}
