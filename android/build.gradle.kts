buildscript {
    // R8, which shrinks the Kotlin code, at a later version than the one AGP brings: AGP 9.5.3's R8 (9.5.29, and the
    // last of its line, 9.5.39) gives one of two slightly different outputs at random, and release builds must be
    // reproducible (docs/ANDROID.md, "Reproducible builds"). Ahead of AGP on this classpath, its classes and its
    // database of Android APIs are the ones used; the app's build checks that it is. From Google's Maven, like AGP.
    repositories { google() }
    dependencies { classpath(libs.r8) }
}
plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.kotlin.serialization) apply false
}
