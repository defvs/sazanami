// The Sazanami Android app. The Rust workspace is the folder above; the app's native library (crates/szn-mobile)
// is built from there by the app module's cargo tasks.
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "sazanami"
include(":app")
