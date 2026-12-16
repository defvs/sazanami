package io.github.defvs.sazanami.core

import android.app.Activity
import android.content.Intent

/** Release builds take no test commands. */
internal object DebugHooks {
    @Suppress("UNUSED_PARAMETER")
    fun handle(activity: Activity, services: AppServices, intent: Intent) = Unit
}
