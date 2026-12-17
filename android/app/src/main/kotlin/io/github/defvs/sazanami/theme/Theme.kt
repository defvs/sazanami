package io.github.defvs.sazanami.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext

/**
 * The app's Material 3 theme: dynamic colour on Android 12 and later unless [choice] turns it off, else the
 * fallback schemes from the logo's blue; light or dark as [choice] says.
 */
@Composable
fun SazanamiTheme(choice: ThemeChoice = ThemeChoice(), content: @Composable () -> Unit) {
    val dark = when (choice.mode) {
        ThemeMode.System -> isSystemInDarkTheme()
        ThemeMode.Light -> false
        ThemeMode.Dark -> true
    }
    MaterialTheme(colorScheme = colorScheme(dark, choice.dynamic), content = content)
}

/** Whether the theme in use is dark (for status bar icons and pictures that differ by theme). */
@Composable
fun ThemeChoice.isDark(): Boolean = when (mode) {
    ThemeMode.System -> isSystemInDarkTheme()
    ThemeMode.Light -> false
    ThemeMode.Dark -> true
}

@Composable
private fun colorScheme(dark: Boolean, dynamic: Boolean): ColorScheme {
    if (dynamic && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        val context = LocalContext.current
        return if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    }
    return if (dark) FallbackDark else FallbackLight
}
