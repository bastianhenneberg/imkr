plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.imkr.app"
    compileSdk = 37

    defaultConfig {
        applicationId = "dev.imkr.app"
        minSdk = 29
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"

        // Only the architectures build.sh builds the Rust core for: a device
        // outside them would install the app and crash at the first call.
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildFeatures {
        compose = true
    }

    // The Rust core and its Kotlin bindings come from ../build.sh, not from
    // the source tree: they are generated from mobile/core on every build.
    sourceSets["main"].kotlin.directories.add("build/generated/uniffi")
    sourceSets["main"].jniLibs.directories.add("build/generated/jniLibs")
}

dependencies {
    val bom = platform("androidx.compose:compose-bom:2026.09.00")
    implementation(bom)
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    // UniFFI's Kotlin bindings call the Rust library through JNA.
    implementation("net.java.dev.jna:jna:5.19.1@aar")
}
