package io.github.defvs.sazanami.core

import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.groups.AppLinks
import io.github.defvs.sazanami.nav.AppShell
import io.github.defvs.sazanami.player.PlayerIntents
import io.github.defvs.sazanami.theme.SazanamiTheme
import io.github.defvs.sazanami.theme.isDark

/** The app's only activity: the Compose shell. Intents (links, notifications) become routes for the shell. */
class MainActivity : ComponentActivity() {
    private val services by lazy { AppServices.of(this) }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) handle(intent)
        setContent {
            val theme by services.theme.choice.collectAsStateWithLifecycle()
            val dark = theme.isDark()
            // The system bars follow the app's theme, which can differ from the system's.
            DisposableEffect(dark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { dark },
                    navigationBarStyle = SystemBarStyle.auto(LIGHT_SCRIM, DARK_SCRIM) { dark },
                )
                onDispose {}
            }
            SazanamiTheme(theme) {
                AppShell(services)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handle(intent)
    }

    private companion object {
        // The scrims Android draws behind three-button navigation (as enableEdgeToEdge's defaults).
        val LIGHT_SCRIM = Color.argb(0xe6, 0xFF, 0xFF, 0xFF)
        val DARK_SCRIM = Color.argb(0x80, 0x1b, 0x1b, 0x1b)
    }

    /** An intent's route, if any (deep links: settings); debug builds also take test commands (DebugHooks). */
    private fun handle(intent: Intent) {
        DebugHooks.handle(this, services, intent)
        PlayerIntents.handle(services, intent)
        services.platform.handleIntent(intent)
        // Links and shared texts (ui-set).
        AppLinks.of(this, intent)?.let { services.navRequests.open(it) }
    }
}
