plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jlleitschuh.gradle.ktlint")
    id("dev.detekt")
}

kotlin {
    compilerOptions {
        allWarningsAsErrors.set(true)
    }
}

detekt {
    buildUponDefaultConfig = true
    config.setFrom(rootProject.file("config/detekt.yml"))
    // No baseline: findings are fixed, not recorded.
}

ktlint {
    version.set("2.0.0") // the engine, not just the plugin
    android.set(true)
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

    testOptions {
        // Robolectric runs the Compose UI tests on the JVM with the app's resources.
        unitTests.isIncludeAndroidResources = true
        unitTests.all { test ->
            // Screenshot tests compare with the PNGs in src/test/screenshots;
            // `-Pscreenshots=record` draws them anew, to look at and commit.
            val record = providers.gradleProperty("screenshots").orNull == "record"
            test.systemProperty(if (record) "roborazzi.test.record" else "roborazzi.test.verify", "true")
        }
    }

    buildTypes {
        release {
            optimization {
                enable = true // R8: code and resource shrinking
            }
            // No rules of our own: :core brings those JNA and the bindings
            // need, every other library its own.
        }
    }

    lint {
        warningsAsErrors = true
        abortOnError = true
        checkReleaseBuilds = true
        error += "UnusedResources"
        // :core too, the generated bindings included: Lint found their use
        // of an API newer than minSdk there.
        checkDependencies = true
        // lifecycle-runtime ships lint checks built against another Lint
        // version; Lint skips them with this warning, which warningsAsErrors
        // would turn into a failed build on every run.
        disable += "ObsoleteLintCustomCheck"
        // "A newer version is available" depends on the day, not on the code:
        // with warningsAsErrors a release upstream turned main red overnight
        // (Gradle 9.9.4, 10.12.2026). Dependabot proposes the updates instead.
        disable += setOf("AndroidGradlePluginVersion", "GradleDependency", "NewerVersionAvailable")
    }
}

dependencies {
    val bom = platform("androidx.compose:compose-bom:2026.09.00")
    implementation(bom)
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.11.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-navigation3:2.11.1")
    implementation("androidx.navigation3:navigation3-runtime:1.2.2")
    implementation("androidx.navigation3:navigation3-ui:1.2.2")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation(project(":core"))

    testImplementation(bom)
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.11.0")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    // ui-test brings Espresso 3.5, which calls InputManager.getInstance(),
    // gone from the Android versions Robolectric runs: every UI test failed.
    testImplementation("androidx.test.espresso:espresso-core:3.7.0")
    // Screenshot tests under Robolectric (Apache-2.0).
    testImplementation("io.github.takahirom.roborazzi:roborazzi:1.81.0")
    testImplementation("io.github.takahirom.roborazzi:roborazzi-compose:1.81.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
