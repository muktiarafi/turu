// Android support code shared across the app's processes (crash records and uploads, the "Send
// crash reports?" dialog, update installer, alerts, and the native text field above the keyboard).
plugins {
    alias(libs.plugins.androidLibrary)
}

android {
    namespace = "com.muktiarafi.turu.shared"
    compileSdk = 36

    defaultConfig {
        minSdk = 26
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_1_8)
    }
}

dependencies {
    // `CrashUploads`: each app brings Sentry's NDK part itself (Turu: `sentry-android`).
    implementation("io.sentry:sentry-android-core:${libs.versions.sentry.get()}")
    // Compat APIs in place of deprecated ones (insets, intents, package info).
    implementation(libs.core)
    testImplementation(libs.junit)
}
