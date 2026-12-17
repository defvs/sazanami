import java.io.RandomAccessFile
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

android {
    namespace = "io.github.defvs.sazanami"
    // Compose, Material 3, core and Coil need API 37.1 or later to compile against; runtime behaviour follows
    // targetSdk (below), not this.
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "io.github.defvs.sazanami"
        minSdk = 26
        targetSdk = 37
        // CI passes one that grows with every commit (-PsznVersionCode), so that each APK installs over the last.
        versionCode = providers.gradleProperty("sznVersionCode").orNull?.toInt() ?: 1
        // The workspace's version (Cargo.toml), as the desktop app and `szn` show it.
        versionName =
            Regex("""(?m)^version = "([^"]+)"""").find(File(workspace, "Cargo.toml").readText())?.groupValues?.get(1)
                ?: "0.0.0"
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
        }
    }

    splits {
        abi {
            // One APK per ABI for release downloads (GitHub, F-Droid); debug builds carry what they were built for.
            isEnable = gradle.startParameter.taskNames.any { it.contains("Release", ignoreCase = true) }
            reset()
            include("arm64-v8a", "x86_64")
            isUniversalApk = false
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
            // The Rust profiles strip debug info and keep symbol names, for panic backtraces in logcat.
            keepDebugSymbols += "**/libszn_mobile.so"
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
// generated from it. Tools come from the environment: `cargo` (or $CARGO) with the Android targets installed,
// cargo-ndk on PATH, ANDROID_NDK_HOME. CARGO_TARGET_DIR is honoured.

/** The ABIs a variant builds: -PsznAbis, else x86_64 for debug and arm64-v8a + x86_64 for release. */
fun abisFor(release: Boolean): List<String> =
    (providers.gradleProperty("sznAbis").orNull ?: if (release) "arm64-v8a,x86_64" else "x86_64")
        .split(',').map { it.trim() }.filter { it.isNotEmpty() }

/** Rust sources the native library is built from (for Gradle's up-to-date checks; cargo is incremental anyway). */
val rustSources = fileTree(workspace) {
    include("Cargo.toml", "Cargo.lock", "crates/**/*.rs", "crates/**/Cargo.toml", "crates/**/uniffi.toml")
    exclude("**/target/**", "crates/szn-app/**", "crates/*/fuzz/**")
}

abstract class CargoNdkTask : DefaultTask() {
    @get:Inject abstract val exec: ExecOperations
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val sources: ConfigurableFileCollection
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val minSdk: Property<Int>
    @get:Internal abstract val workspace: DirectoryProperty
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
        exec.exec {
            workingDir = workspace.get().asFile
            executable = System.getenv("CARGO") ?: "cargo"
            args(args)
        }
        // cargo-ndk copies every shared library the build made; a dependency's own cdylib (if-watch) is not ours.
        out.walkTopDown().filter { it.isFile && it.name != "libszn_mobile.so" }.forEach { it.delete() }
    }
}

abstract class UniffiBindgenTask : DefaultTask() {
    @get:Inject abstract val exec: ExecOperations
    @get:InputDirectory @get:PathSensitive(PathSensitivity.RELATIVE) abstract val libs: DirectoryProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val sources: ConfigurableFileCollection
    @get:Internal abstract val workspace: DirectoryProperty
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        val lib = libs.get().asFile.walkTopDown().first { it.name == "libszn_mobile.so" }
        exec.exec {
            workingDir = workspace.get().asFile
            executable = System.getenv("CARGO") ?: "cargo"
            args("run", "--locked", "-q", "-p", "szn-mobile-bindgen", "--bin", "uniffi-bindgen", "--",
                "generate", "--library", lib.absolutePath, "--language", "kotlin", "--out-dir", out.absolutePath,
                "--no-format")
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
        val cargo = tasks.register<CargoNdkTask>("cargoNdk$name") {
            description = "Builds the native library (crates/szn-mobile) for the $name variant."
            sources.from(rustSources)
            abis.set(abisFor(release))
            profile.set(if (release) "android-release" else "android-debug")
            minSdk.set(26)
            workspace.set(rootDir.parentFile)
            outputDir.set(layout.buildDirectory.dir("rust/$name/jniLibs"))
        }
        val bindgen = tasks.register<UniffiBindgenTask>("uniffiBindgen$name") {
            description = "Generates the Kotlin bindings of the native library for the $name variant."
            libs.set(cargo.flatMap { it.outputDir })
            sources.from(rustSources)
            workspace.set(rootDir.parentFile)
            outputDir.set(layout.buildDirectory.dir("generated/uniffi/$name/kotlin"))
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
