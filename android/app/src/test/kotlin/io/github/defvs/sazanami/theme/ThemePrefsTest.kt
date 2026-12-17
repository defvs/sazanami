package io.github.defvs.sazanami.theme

import androidx.compose.ui.graphics.toArgb
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class ThemePrefsTest {
    @Test
    fun aChoiceIsKept() {
        val context = ApplicationProvider.getApplicationContext<android.app.Application>()
        val prefs = ThemePrefs(context)
        assertEquals(ThemeChoice(ThemeMode.System, dynamic = true), prefs.choice.value)
        prefs.setMode(ThemeMode.Dark)
        prefs.setDynamic(false)
        assertEquals(ThemeChoice(ThemeMode.Dark, dynamic = false), prefs.choice.value)
        assertEquals(ThemeChoice(ThemeMode.Dark, dynamic = false), ThemePrefs(context).choice.value)
    }

    @Test
    fun theFallbackSchemesAreTheLogosBlue() {
        assertEquals(0xFF29638A.toInt(), FallbackLight.primary.toArgb())
        assertEquals(0xFF97CCF8.toInt(), FallbackDark.primary.toArgb())
    }
}
