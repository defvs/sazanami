import com.android.build.api.variant.FilterConfiguration
import java.io.ByteArrayOutputStream
import java.io.RandomAccessFile
import java.util.Properties
import java.util.zip.ZipEntry
import java.util.zip.ZipFile
import org.gradle.process.ExecOperations
import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

/** The Rust workspace: the repository root, above this Gradle project. */
val workspace: File = rootDir.parentFile

/** The tools release builds use, one place for CI, tools/android/build.sh and F-Droid: android/toolchain.properties. */
val pins: Map<String, String> = Properties().apply { File(rootDir, "toolchain.properties").reader().use { load(it) } }
    .let { p -> p.stringPropertyNames().associateWith { p.getProperty(it).trim() } }

fun pin(key: String): String = pins[key] ?: error("android/toolchain.properties has no $key")

// R8, which shrinks release builds, must be the one put ahead of AGP's own on the build script's classpath
// (android/build.gradle.kts): AGP's gives one of two outputs at random, and release builds would not be reproducible.
com.android.tools.r8.Version.getVersionString().substringBefore(' ').let { r8 ->
    val pinned = libs.versions.r8.get()
    check(r8 == pinned) { "R8 $r8 on the build's classpath, not $pinned (gradle/libs.versions.toml)" }
}

/** The workspace's Cargo.toml: the version (as the desktop app and `szn` show it) and the Android version code. */
val cargoToml: String = File(workspace, "Cargo.toml").readText()
val appVersion: String = Regex("""(?m)^version = "([^"]+)"""").find(cargoToml)?.groupValues?.get(1) ?: "0.0.0"

/**
 * The version code of this version, `[workspace.metadata.android] version-code` in Cargo.toml (docs/ANDROID.md,
 * "Version codes"): X.Y.Z is X·10⁸ + Y·10⁶ + Z·10⁴; a prerelease X.Y.Z-… is one of the nine thousands below it.
 * It is written out (not computed here) because F-Droid's update checker reads it from the file at each tag.
 */
val versionCodeBase: Int = run {
    val code = Regex("""(?m)^version-code = (\d+)""").find(cargoToml)?.groupValues?.get(1)?.toInt()
        ?: error("Cargo.toml: no version-code in [workspace.metadata.android]")
    val m = Regex("""(\d+)\.(\d+)\.(\d+)(-.+)?""").matchEntire(appVersion)
        ?: error("Cargo.toml: version $appVersion is not X.Y.Z or X.Y.Z-label")
    val (x, y, z) = m.groupValues.drop(1).take(3).map { it.toInt() }
    require(x <= 20 && y <= 99 && z <= 99) { "version $appVersion: the version code scheme takes X ≤ 20, Y and Z ≤ 99" }
    val final = x * 100_000_000 + y * 1_000_000 + z * 10_000
    if (m.groupValues[4].isEmpty()) {
        require(code == final) { "Cargo.toml: version-code for $appVersion is $final, not $code" }
    } else {
        require(code in (final - 9_000)..(final - 1_000) && code % 1_000 == 0) {
            "Cargo.toml: version-code for the prerelease $appVersion is a multiple of 1000 from ${final - 9_000} to " +
                "${final - 1_000} (below $final, the final release's), not $code"
        }
    }
    code
}

/**
 * The build number: 0 for releases (and F-Droid's builds), the number of commits since the version code changed for
 * nightly and CI builds (tools/android/build-number.sh), so that each installs over the one before.
 */
val buildNumber: Int = (providers.gradleProperty("sznBuildNumber").orNull?.toInt() ?: 0).also {
    val max = if (versionCodeBase % 10_000 == 0) 999 else 99
    require(it in 0..max) { "-PsznBuildNumber=$it: 0 to $max for $appVersion (docs/ANDROID.md, \"Version codes\")" }
}

/** The last digit of the version code: one per ABI, so that F-Droid can list both APKs of a version. */
val abiDigits = mapOf("arm64-v8a" to 1, "x86_64" to 2)

fun versionCodeFor(abi: String?): Int =
    versionCodeBase + buildNumber * 10 + if (abi == null) 0 else abiDigits[abi] ?: error("no version code digit for $abi")

android {
    namespace = "io.github.defvs.sazanami"
    // Compose, Material 3, core and Coil need API 37.1 or later to compile against; runtime behaviour follows
    // targetSdk (below), not this.
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    ndkVersion = pin("NDK_VERSION")
    buildToolsVersion = pin("BUILD_TOOLS_VERSION")

    defaultConfig {
        applicationId = "io.github.defvs.sazanami"
        minSdk = 26
        targetSdk = 37
        // Per ABI for split APKs (androidComponents below); this one is for APKs with every ABI (debug builds).
        versionCode = versionCodeFor(null)
        versionName = appVersion
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    signingConfigs {
        // A release key from the environment when there is one (CI's secret, the owner's key); else release builds
        // are left unsigned.
        val store = System.getenv("SZN_KEYSTORE")
        if (store != null) {
            create("release") {
                storeFile = file(store)
                storePassword = System.getenv("SZN_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("SZN_KEY_ALIAS")
                keyPassword = System.getenv("SZN_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
            // No META-INF/version-control-info.textproto: an APK built from a source tarball would differ.
            vcsInfo { include = false }
        }
    }

    // No dependency list in the signing block: it is encrypted to Google's key, so nobody else can read or check it,
    // and F-Droid refuses APKs that carry it.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    splits {
        abi {
            // One APK per ABI for release downloads (GitHub, F-Droid); debug builds carry what they were built for.
            isEnable = gradle.startParameter.taskNames.any { it.contains("Release", ignoreCase = true) }
            reset()
            // The ABIs built (-PsznAbis): F-Droid builds one per run. Lint cannot see that x86_64 is among them.
            //noinspection ChromeOsAbiSupport
            include(*abisFor(true).toTypedArray())
            // A universal APK too, never published: it is the build's main output, so that every ABI's APK has a
            // version code of its own and AGP writes each one's manifest the same way, whichever ABIs are built
            // (otherwise the main ABI's manifest is a copy and the others are rewritten, a blank line apart).
            isUniversalApk = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        jniLibs {
            // The Rust profiles strip debug info and keep symbol names, for panic backtraces in logcat. The other
            // libraries (JNA, androidx) go in as their AARs ship them: AGP strips them only when it finds an NDK,
            // so stripping would make the APK depend on the machine.
            keepDebugSymbols += "**/*.so"
        }
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
    }

    lint {
        // Lint runs in CI; the version checks would fail the build each time a library moves. The target SDK
        // is a decision (docs/ANDROID.md), not something lint should move.
        disable += setOf("GradleDependency", "NewerVersionAvailable", "AndroidGradlePluginVersion", "OldTargetApi")
        abortOnError = true
        warningsAsErrors = false
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    val bom = platform(libs.compose.bom)
    implementation(bom)
    androidTestImplementation(bom)

    implementation(libs.core.ktx)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.lifecycle.viewmodel.navigation3)
    implementation(libs.lifecycle.process)
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.compose.material3)
    implementation(libs.compose.material3.adaptive)
    implementation(libs.compose.material3.adaptive.layout)
    implementation(libs.compose.material3.adaptive.navigation.suite)
    implementation(libs.compose.material3.adaptive.navigation3)
    implementation(libs.compose.material.icons.extended)
    implementation(libs.navigation3.runtime)
    implementation(libs.navigation3.ui)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.coil.compose)
    implementation(libs.coil.core)
    // UniFFI's Kotlin bindings call the native library through JNA.
    // The AAR carries libjnidispatch.so for each ABI; the plain JAR has only desktop libraries.
    implementation(libs.jna) {
        artifact {
            name = "jna"
            type = "aar"
            extension = "aar"
        }
    }

    debugImplementation(libs.compose.ui.tooling)
    debugImplementation(libs.compose.ui.test.manifest)

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.robolectric)
    testImplementation(libs.androidx.test.core)
    testImplementation(libs.compose.ui.test.junit4)
    testImplementation(bom)

    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.androidx.test.core)
    androidTestImplementation(libs.kotlinx.coroutines.test)
    androidTestImplementation(libs.uiautomator)
    androidTestImplementation(libs.compose.ui.test.junit4)

    // player: Media3 (ExoPlayer, the media session and its notification), and awaiting its futures.
    implementation(libs.media3.exoplayer)
    implementation(libs.media3.session)
    implementation(libs.media3.common)
    implementation(libs.kotlinx.coroutines.guava)
}

// ---------------------------------------------------------------------------------------------------------------
// The native library: crates/szn-mobile built with cargo-ndk for the variant's ABIs, then UniFFI's Kotlin bindings
// generated from it. Debug builds take the tools the environment has: `cargo` (or $CARGO) with the Android targets
// installed, cargo-ndk on PATH, ANDROID_NDK_HOME. Release builds use the versions in android/toolchain.properties
// (Rust through rustup when it is there, the NDK from the SDK), check them, and map the build's own paths out of the
// library, so that the APK is the same on any machine (docs/ANDROID.md, "Reproducible builds"). CARGO_TARGET_DIR is
// honoured.

/** The ABIs a variant builds: -PsznAbis, else x86_64 for debug and arm64-v8a + x86_64 for release. */
fun abisFor(release: Boolean): List<String> =
    (providers.gradleProperty("sznAbis").orNull ?: if (release) "arm64-v8a,x86_64" else "x86_64")
        .split(',').map { it.trim() }.filter { it.isNotEmpty() }

/** Rust sources the native library is built from (for Gradle's up-to-date checks; cargo is incremental anyway). */
val rustSources = fileTree(workspace) {
    include("Cargo.toml", "Cargo.lock", "crates/**/*.rs", "crates/**/Cargo.toml", "crates/**/uniffi.toml",
        "vendor/**/*.rs", "vendor/**/Cargo.toml")
    exclude("**/target/**", "crates/szn-app/**", "crates/*/fuzz/**")
}

/** Runs cargo: the environment's for debug builds, the pinned toolchain (checked) for release builds. */
abstract class RustTask : DefaultTask() {
    @get:Inject abstract val exec: ExecOperations
    @get:Internal abstract val workspace: DirectoryProperty
    /** Release builds: the pinned tools, and the build's paths mapped out of the library. */
    @get:Input abstract val pinned: Property<Boolean>
    @get:Input abstract val rustVersion: Property<String>
    @get:Input abstract val cargoNdkVersion: Property<String>
    @get:Input abstract val ndkVersion: Property<String>
    @get:Input abstract val jdkVersion: Property<String>
    /** -PsznUnpinned=true: other versions are only a warning (the APK will not match CI's or F-Droid's). */
    @get:Internal abstract val unpinned: Property<Boolean>
    @get:Internal abstract val sdkDir: DirectoryProperty

    /** The cargo to run and the environment to run it in (set and removed variables). */
    protected class Cargo(val path: String, val env: Map<String, String>, val unset: Set<String>)

    private fun mismatch(message: String) {
        if (unpinned.getOrElse(false)) {
            logger.warn("warning: $message; built anyway (-PsznUnpinned), not reproducibly")
        } else {
            throw GradleException("$message (android/toolchain.properties; -PsznUnpinned=true builds anyway, but the " +
                "APK will not match CI's or F-Droid's)")
        }
    }

    protected fun output(executable: String, vararg args: String, env: Map<String, String> = emptyMap()): String? {
        val out = ByteArrayOutputStream()
        val result = exec.exec {
            executable(executable)
            args(*args)
            environment(env)
            standardOutput = out
            errorOutput = ByteArrayOutputStream()
            isIgnoreExitValue = true
        }
        return if (result.exitValue == 0) out.toString().trim() else null
    }

    private fun rustup(): String? {
        val home = System.getenv("CARGO_HOME") ?: "${System.getProperty("user.home")}/.cargo"
        return (System.getenv("PATH").orEmpty().split(File.pathSeparator) + "$home/bin")
            .map { File(it, "rustup") }.firstOrNull { it.canExecute() }?.path
    }

    protected fun cargo(): Cargo {
        if (!pinned.get()) return Cargo(System.getenv("CARGO") ?: "cargo", emptyMap(), emptySet())
        val env = mutableMapOf<String, String>()
        // Settings from the environment that would change the library: compiler flags, profile overrides.
        val unset = System.getenv().keys.filter { k ->
            k in setOf("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS", "CARGO_INCREMENTAL", "CFLAGS",
                "CXXFLAGS", "TARGET_CFLAGS", "TARGET_CXXFLAGS") ||
                listOf("CARGO_PROFILE_", "CFLAGS_", "CXXFLAGS_").any { k.startsWith(it) } ||
                (k.startsWith("CARGO_TARGET_") && k.endsWith("_RUSTFLAGS"))
        }.toMutableSet()

        // Rust: rustup's toolchain of that version when rustup is there, else the environment's.
        val want = rustVersion.get()
        val rustup = rustup()
        var cargo = System.getenv("CARGO") ?: "cargo"
        var rustc = System.getenv("RUSTC") ?: "rustc"
        if (rustup != null) {
            val found = output(rustup, "which", "--toolchain", want, "cargo")
            if (found == null) {
                throw GradleException("Rust $want is not installed: rustup toolchain install $want --profile minimal " +
                    "--target aarch64-linux-android,x86_64-linux-android")
            }
            cargo = found
            rustc = output(rustup, "which", "--toolchain", want, "rustc") ?: rustc
            env["RUSTUP_TOOLCHAIN"] = want
        }
        env["RUSTC"] = rustc
        val rustcVersion = output(rustc, "-V").orEmpty()
        if (!rustcVersion.startsWith("rustc $want ")) mismatch("release builds use Rust $want, not '$rustcVersion'")

        // cargo-ndk
        val ndkTool = output(cargo, "ndk", "--version", env = env).orEmpty()
        if (ndkTool != "cargo-ndk ${cargoNdkVersion.get()}") {
            mismatch("release builds use cargo-ndk ${cargoNdkVersion.get()}, not '$ndkTool' " +
                "(cargo install cargo-ndk --locked --version ${cargoNdkVersion.get()})")
        }

        // The NDK: the SDK's ndk/<version>, else ANDROID_NDK_HOME.
        val ndk = sdkDir.get().asFile.resolve("ndk/${ndkVersion.get()}").takeIf { it.isDirectory }
            ?: System.getenv("ANDROID_NDK_HOME")?.let(::File)
            ?: throw GradleException("no NDK ${ndkVersion.get()}: sdkmanager \"ndk;${ndkVersion.get()}\"")
        val revision = ndk.resolve("source.properties").takeIf { it.isFile }
            ?.let { f -> Properties().apply { f.reader().use { load(it) } }.getProperty("Pkg.Revision") }
        if (revision != ndkVersion.get()) mismatch("release builds use NDK ${ndkVersion.get()}, not $revision ($ndk)")
        env["ANDROID_NDK_HOME"] = ndk.path
        unset += listOf("ANDROID_NDK_ROOT", "ANDROID_NDK_PATH", "NDK_HOME")

        // The JDK that compiles the Kotlin code (this one: no Gradle toolchain is set).
        val jdk = Runtime.version().feature().toString()
        if (jdk != jdkVersion.get()) mismatch("release builds use JDK ${jdkVersion.get()}, not $jdk")

        // Paths that end up in the library (panic messages name source files): the registry's sources and the
        // workspace's (its own crates are relative already, the build scripts' output is not). Rust's standard
        // library is /rustc/<commit>/ already. tools/android/rustc-remap.sh maps them out. Not through RUSTFLAGS:
        // Cargo puts RUSTFLAGS in its file names (not in symbol names), and fat LTO links the crates in the order
        // of those names, so the build's folders would change the library's layout.
        val home = System.getenv("CARGO_HOME") ?: "${System.getProperty("user.home")}/.cargo"
        env["RUSTC_WRAPPER"] = workspace.get().asFile.resolve("tools/android/rustc-remap.sh").path
        env["SZN_REMAP_CARGO_HOME"] = File(home).absolutePath
        env["SZN_REMAP_WORKSPACE"] = workspace.get().asFile.absolutePath
        System.getenv("CARGO_TARGET_DIR")?.let { env["SZN_REMAP_TARGET"] = workspace.get().asFile.resolve(it).path }
        unset += listOf("RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
            "SZN_REMAP_TARGET")
        return Cargo(cargo, env, unset)
    }

    protected fun runCargo(cargo: Cargo, vararg args: String) {
        exec.exec {
            workingDir = workspace.get().asFile
            executable = cargo.path
            args(*args)
            cargo.unset.forEach { environment.remove(it) }
            environment(cargo.env)
        }
    }
}

abstract class CargoNdkTask : RustTask() {
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val sources: ConfigurableFileCollection
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val minSdk: Property<Int>
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun build() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        val args = mutableListOf("ndk")
        abis.get().forEach { args += listOf("-t", it) }
        args += listOf("-P", minSdk.get().toString(), "-o", out.absolutePath, "build", "--locked",
            "--profile", profile.get(), "-p", "szn-mobile", "--lib")
        runCargo(cargo(), *args.toTypedArray())
        // cargo-ndk copies every shared library the build made; a dependency's own cdylib (if-watch) is not ours.
        out.walkTopDown().filter { it.isFile && it.name != "libszn_mobile.so" }.forEach { it.delete() }
    }
}

abstract class UniffiBindgenTask : RustTask() {
    @get:InputDirectory @get:PathSensitive(PathSensitivity.RELATIVE) abstract val libs: DirectoryProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val sources: ConfigurableFileCollection
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        // One library per ABI, taken in a fixed order. The bindings must not depend on the ABI: F-Droid builds each
        // APK on its own, from that ABI's library alone, and has to get the same code as CI.
        val found = libs.get().asFile.walkTopDown().filter { it.name == "libszn_mobile.so" }.sortedBy { it.path }
            .toList()
        require(found.isNotEmpty()) { "no libszn_mobile.so in ${libs.get().asFile}" }
        val cargo = cargo()
        fun bindgen(lib: File, dir: File) = runCargo(cargo, "run", "--locked", "-q", "-p", "szn-mobile-bindgen",
            "--bin", "uniffi-bindgen", "--", "generate", "--library", lib.absolutePath, "--language", "kotlin",
            "--out-dir", dir.absolutePath, "--no-format")
        bindgen(found.first(), out)
        val tmp = temporaryDir
        for (lib in found.drop(1)) {
            tmp.deleteRecursively()
            bindgen(lib, tmp)
            val a = out.walkTopDown().filter { it.isFile }.associate { it.relativeTo(out).path to it.readBytes() }
            val b = tmp.walkTopDown().filter { it.isFile }.associate { it.relativeTo(tmp).path to it.readBytes() }
            require(a.keys == b.keys && a.all { (k, v) -> v.contentEquals(b.getValue(k)) }) {
                "the Kotlin bindings from ${lib.parentFile.name} differ from ${found.first().parentFile.name}'s"
            }
        }
    }
}

/**
 * Checks that an APK's native libraries work on 16 KB-page devices: every ELF LOAD segment aligned to 16 KB or more,
 * and every library stored uncompressed at a 16 KB-aligned offset (what `zipalign -c -P 16` checks).
 */
abstract class PageAlignCheckTask : DefaultTask() {
    @get:InputFiles abstract val apks: ConfigurableFileCollection

    @TaskAction
    fun check() {
        val found = apks.asFileTree.matching { include("**/*.apk") }.files
        require(found.isNotEmpty()) { "no APK to check" }
        for (apk in found) {
            ZipFile(apk).use { zip ->
                val libs = zip.entries().asSequence().filter { it.name.endsWith(".so") }.toList()
                require(libs.isNotEmpty()) { "${apk.name}: no native libraries" }
                for (e in libs) {
                    require(e.method == ZipEntry.STORED) { "${apk.name}: ${e.name} is compressed" }
                    val bytes = zip.getInputStream(e).readBytes()
                    val minAlign = elfLoadAlign(bytes)
                    require(minAlign >= 16384) { "${apk.name}: ${e.name} has LOAD alignment $minAlign" }
                }
            }
            RandomAccessFile(apk, "r").use { raf -> checkOffsets(apk.name, raf) }
            logger.lifecycle("${apk.name}: native libraries 16 KB-aligned")
        }
    }

    private fun elfLoadAlign(b: ByteArray): Long {
        require(b.size > 64 && b[0] == 0x7f.toByte() && b[1] == 'E'.code.toByte()) { "not an ELF file" }
        require(b[4] == 2.toByte()) { "not a 64-bit ELF file" }
        fun u16(o: Int) = (b[o].toInt() and 0xff) or ((b[o + 1].toInt() and 0xff) shl 8)
        fun u32(o: Int) = u16(o).toLong() or (u16(o + 2).toLong() shl 16)
        fun u64(o: Int) = u32(o) or (u32(o + 4) shl 32)
        val phoff = u64(0x20).toInt()
        val phentsize = u16(0x36)
        val phnum = u16(0x38)
        var min = Long.MAX_VALUE
        for (i in 0 until phnum) {
            val p = phoff + i * phentsize
            if (u32(p) == 1L) min = minOf(min, u64(p + 0x30))
        }
        return min
    }

    /** Walks the local file headers: each stored .so's data must start at a multiple of 16 KB. */
    private fun checkOffsets(name: String, raf: RandomAccessFile) {
        fun le16(): Int = raf.read() or (raf.read() shl 8)
        fun le32(): Long = le16().toLong() or (le16().toLong() shl 16)
        var pos = 0L
        while (pos + 30 <= raf.length()) {
            raf.seek(pos)
            if (le32() != 0x04034b50L) break
            raf.seek(pos + 8)
            val method = le16()
            raf.seek(pos + 18)
            val compressed = le32()
            raf.seek(pos + 26)
            val nameLen = le16()
            val extraLen = le16()
            val nameBytes = ByteArray(nameLen)
            raf.readFully(nameBytes)
            val entry = String(nameBytes)
            val data = pos + 30 + nameLen + extraLen
            if (entry.endsWith(".so") && method == 0) {
                require(data % 16384 == 0L) { "$name: $entry starts at $data, not 16 KB-aligned" }
            }
            pos = data + compressed
        }
    }
}

androidComponents {
    onVariants { variant ->
        val name = variant.name.replaceFirstChar { it.uppercase() }
        val release = variant.buildType == "release"
        fun RustTask.tools() {
            workspace.set(rootDir.parentFile)
            pinned.set(release)
            rustVersion.set(pin("RUST_VERSION"))
            cargoNdkVersion.set(pin("CARGO_NDK_VERSION"))
            ndkVersion.set(pin("NDK_VERSION"))
            jdkVersion.set(pin("JDK_VERSION"))
            unpinned.set(providers.gradleProperty("sznUnpinned").map { it.toBoolean() }.orElse(false))
            sdkDir.set(androidComponents.sdkComponents.sdkDirectory)
        }
        val cargo = tasks.register<CargoNdkTask>("cargoNdk$name") {
            description = "Builds the native library (crates/szn-mobile) for the $name variant."
            tools()
            sources.from(rustSources)
            abis.set(abisFor(release))
            profile.set(if (release) "android-release" else "android-debug")
            minSdk.set(26)
            outputDir.set(layout.buildDirectory.dir("rust/$name/jniLibs"))
        }
        val bindgen = tasks.register<UniffiBindgenTask>("uniffiBindgen$name") {
            description = "Generates the Kotlin bindings of the native library for the $name variant."
            tools()
            libs.set(cargo.flatMap { it.outputDir })
            sources.from(rustSources)
            outputDir.set(layout.buildDirectory.dir("generated/uniffi/$name/kotlin"))
        }
        // One version code per ABI APK (docs/ANDROID.md, "Version codes").
        variant.outputs.forEach { output ->
            val abi = output.filters.find { it.filterType == FilterConfiguration.FilterType.ABI }?.identifier
            output.versionCode.set(versionCodeFor(abi))
        }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargo, CargoNdkTask::outputDir)
        // JNA and Compose bring libraries for every ABI: package only those the native library was built for, so
        // that an APK never installs on a device it cannot run on.
        val built = abisFor(release)
        variant.packaging.jniLibs.excludes.addAll(
            listOf("armeabi", "armeabi-v7a", "arm64-v8a", "mips", "mips64", "x86", "x86_64", "riscv64")
                .filter { it !in built }
                .map { "lib/$it/**" },
        )
        variant.sources.kotlin?.addGeneratedSourceDirectory(bindgen, UniffiBindgenTask::outputDir)
        if (release) {
            val check = tasks.register<PageAlignCheckTask>("checkPageAlign$name") {
                description = "Checks that the $name APKs' native libraries are 16 KB-aligned."
                apks.from(variant.artifacts.get(com.android.build.api.artifact.SingleArtifact.APK))
            }
            tasks.matching { it.name == "assemble$name" }.configureEach { finalizedBy(check) }
        }
    }
}
