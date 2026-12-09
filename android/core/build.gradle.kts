// The Rust core as the app sees it: the Kotlin bindings UniFFI generates and
// the core's native library, both made by ../build.sh from mobile/core on
// every build. Nothing here is written by hand, so the app's gates (ktlint,
// detekt, allWarningsAsErrors) don't run here; Lint does, through the app.
plugins {
    id("com.android.library")
}

android {
    namespace = "dev.imkr.core"
    compileSdk = 37

    defaultConfig {
        minSdk = 29
        // JNA and the bindings, kept in every app that shrinks with R8.
        consumerProguardFiles("consumer-rules.pro")
    }

    sourceSets["main"].kotlin.directories.add("build/generated/uniffi")
    sourceSets["main"].jniLibs.directories.add("build/generated/jniLibs")
}

dependencies {
    // UniFFI's Kotlin bindings call the Rust library through JNA; the `@aar`
    // brings JNA's native part.
    api("net.java.dev.jna:jna:5.19.1@aar")
    // The generated cleaner is marked @RequiresApi.
    implementation("androidx.annotation:annotation:1.11.0")
}
