// The Kotlin component of the `rustls-platform-verifier` Rust crate, built from the upstream
// sources in the vendor/rustls-platform-verifier git submodule (as ruffle-android does), so it
// doesn't have to be fetched from upstream's own Maven repository.
//
// The Rust side calls into this code via JNI, so they must be kept in sync: the submodule must
// be at the upstream commit that the `rustls-platform-verifier-android` crate in Cargo.lock was
// published from (`.cargo_vcs_info.json` in the crate). The check below catches the submodule
// not being updated along with Cargo.lock.

plugins {
    alias(libs.plugins.androidLibrary)
}

// Relative to this module's folder so the submodule path doesn't depend on rootProject.projectDir.
val upstreamDir = projectDir.resolve("../vendor/rustls-platform-verifier").normalize()
val upstreamSources = upstreamDir.resolve("android/rustls-platform-verifier/src/main")

android {
    namespace = "org.rustls.platformverifier"
    compileSdk = 36

    defaultConfig {
        minSdk = 26

        // Only used by upstream's own tests.
        buildConfigField("boolean", "TEST", "false")
    }

    sourceSets {
        named("main") {
            manifest.srcFile(upstreamSources.resolve("AndroidManifest.xml"))
            java.directories.add(upstreamSources.resolve("java").path)
            // AGP 9's built-in Kotlin compiles only `kotlin` folders (ruffle-android turns the
            // new DSL off, where `java` ones count too).
            kotlin.directories.add(upstreamSources.resolve("java").path)
            res.directories.add(upstreamSources.resolve("res").path)
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_1_8)
    }
}

val checkCargoLockVersion = tasks.register("checkCargoLockVersion") {
    val crateName = "rustls-platform-verifier-android"
    // The workspace's lock file, two folders up.
    val lockFile = projectDir.resolve("../../Cargo.lock").normalize()
    val crateManifest = upstreamDir.resolve("android-release-support/Cargo.toml")
    val submodulePath = upstreamDir.relativeTo(projectDir.parentFile)
    inputs.file(lockFile)
    // Not `inputs.file`, so that a missing submodule gets the error message below.
    inputs.files(crateManifest)
    doLast {
        check(crateManifest.exists()) {
            "The android/$submodulePath submodule is missing, run: git submodule update --init"
        }

        fun versionAfter(lines: List<String>, nameLine: String): String? {
            val nameIdx = lines.indexOfFirst { it.trim() == nameLine }
            if (nameIdx < 0) return null
            return lines.drop(nameIdx + 1)
                .firstOrNull { it.trimStart().startsWith("version = ") }
                ?.substringAfter('"')
                ?.substringBefore('"')
        }

        val nameLine = "name = \"$crateName\""
        val lockedVersion = versionAfter(lockFile.readLines(), nameLine)
        val vendoredVersion = versionAfter(crateManifest.readLines(), nameLine)
        check(lockedVersion == vendoredVersion) {
            "Cargo.lock has $crateName $lockedVersion, but the android/$submodulePath " +
                "submodule has $vendoredVersion. See rustls-platform-verifier/build.gradle.kts."
        }
    }
}

tasks.named("preBuild") {
    dependsOn(checkCargoLockVersion)
}
