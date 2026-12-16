package io.github.defvs.sazanami.theme

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color

// The fallback schemes, for Android 11 and older (no dynamic colour) and when dynamic colour is off: Material's
// tonal-spot schemes (2021 spec, the one Android 12 to 15 build from a wallpaper) from the logo's blue, #5299CC.
// Generated with material-color-utilities; regenerate rather than edit one colour by hand.

/** The logo's colours. */
object LogoColors {
    val Navy = Color(0xFF1C4A6E)
    val Wave1 = Color(0xFFB2DEF3)
    val Wave2 = Color(0xFF78B8DC)
    val Wave3 = Color(0xFF5299CC)
}

val FallbackLight = lightColorScheme(
    primary = Color(0xFF29638A),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFCBE6FF),
    onPrimaryContainer = Color(0xFF004B71),
    inversePrimary = Color(0xFF97CCF8),
    secondary = Color(0xFF50606F),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFD3E4F6),
    onSecondaryContainer = Color(0xFF394956),
    tertiary = Color(0xFF65587B),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFEBDCFF),
    onTertiaryContainer = Color(0xFF4D4162),
    background = Color(0xFFF7F9FF),
    onBackground = Color(0xFF181C20),
    surface = Color(0xFFF7F9FF),
    onSurface = Color(0xFF181C20),
    surfaceVariant = Color(0xFFDDE3EA),
    onSurfaceVariant = Color(0xFF41474D),
    surfaceTint = Color(0xFF29638A),
    inverseSurface = Color(0xFF2D3135),
    inverseOnSurface = Color(0xFFEEF1F6),
    error = Color(0xFFBA1A1A),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFFFDAD6),
    onErrorContainer = Color(0xFF93000A),
    outline = Color(0xFF72787E),
    outlineVariant = Color(0xFFC1C7CE),
    scrim = Color(0xFF000000),
    surfaceBright = Color(0xFFF7F9FF),
    surfaceContainer = Color(0xFFEBEEF3),
    surfaceContainerHigh = Color(0xFFE5E8ED),
    surfaceContainerHighest = Color(0xFFE0E3E8),
    surfaceContainerLow = Color(0xFFF1F4F9),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceDim = Color(0xFFD7DADF),
    primaryFixed = Color(0xFFCBE6FF),
    primaryFixedDim = Color(0xFF97CCF8),
    onPrimaryFixed = Color(0xFF001E30),
    onPrimaryFixedVariant = Color(0xFF004B71),
    secondaryFixed = Color(0xFFD3E4F6),
    secondaryFixedDim = Color(0xFFB8C8D9),
    onSecondaryFixed = Color(0xFF0C1D29),
    onSecondaryFixedVariant = Color(0xFF394956),
    tertiaryFixed = Color(0xFFEBDCFF),
    tertiaryFixedDim = Color(0xFFD0C0E8),
    onTertiaryFixed = Color(0xFF211634),
    onTertiaryFixedVariant = Color(0xFF4D4162),
)

val FallbackDark = darkColorScheme(
    primary = Color(0xFF97CCF8),
    onPrimary = Color(0xFF00344F),
    primaryContainer = Color(0xFF004B71),
    onPrimaryContainer = Color(0xFFCBE6FF),
    inversePrimary = Color(0xFF29638A),
    secondary = Color(0xFFB8C8D9),
    onSecondary = Color(0xFF22323F),
    secondaryContainer = Color(0xFF394956),
    onSecondaryContainer = Color(0xFFD3E4F6),
    tertiary = Color(0xFFD0C0E8),
    onTertiary = Color(0xFF362B4A),
    tertiaryContainer = Color(0xFF4D4162),
    onTertiaryContainer = Color(0xFFEBDCFF),
    background = Color(0xFF101417),
    onBackground = Color(0xFFE0E3E8),
    surface = Color(0xFF101417),
    onSurface = Color(0xFFE0E3E8),
    surfaceVariant = Color(0xFF41474D),
    onSurfaceVariant = Color(0xFFC1C7CE),
    surfaceTint = Color(0xFF97CCF8),
    inverseSurface = Color(0xFFE0E3E8),
    inverseOnSurface = Color(0xFF2D3135),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF690005),
    errorContainer = Color(0xFF93000A),
    onErrorContainer = Color(0xFFFFDAD6),
    outline = Color(0xFF8B9198),
    outlineVariant = Color(0xFF41474D),
    scrim = Color(0xFF000000),
    surfaceBright = Color(0xFF363A3E),
    surfaceContainer = Color(0xFF1C2024),
    surfaceContainerHigh = Color(0xFF262A2E),
    surfaceContainerHighest = Color(0xFF313539),
    surfaceContainerLow = Color(0xFF181C20),
    surfaceContainerLowest = Color(0xFF0B0F12),
    surfaceDim = Color(0xFF101417),
    primaryFixed = Color(0xFFCBE6FF),
    primaryFixedDim = Color(0xFF97CCF8),
    onPrimaryFixed = Color(0xFF001E30),
    onPrimaryFixedVariant = Color(0xFF004B71),
    secondaryFixed = Color(0xFFD3E4F6),
    secondaryFixedDim = Color(0xFFB8C8D9),
    onSecondaryFixed = Color(0xFF0C1D29),
    onSecondaryFixedVariant = Color(0xFF394956),
    tertiaryFixed = Color(0xFFEBDCFF),
    tertiaryFixedDim = Color(0xFFD0C0E8),
    onTertiaryFixed = Color(0xFF211634),
    onTertiaryFixedVariant = Color(0xFF4D4162),
)
