import org.gradle.api.tasks.testing.logging.TestExceptionFormat
import org.gradle.api.tasks.testing.logging.TestLogEvent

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

/**
 * One version with imkr. The release workflow passes the tag's
 * (`-PimkrVersion=0.21.156`, or ORG_GRADLE_PROJECT_imkrVersion); without it,
 * the version in the repository's Cargo.toml. Only MAJOR.MINOR.PATCH: the app
 * compares it with the machine's to offer an update.
 */
val imkrVersion: String =
    providers.gradleProperty("imkrVersion").orNull ?: run {
        val cargo = rootProject.file("../Cargo.toml").readText()
        Regex("""(?m)^version\s*=\s*"([^"]+)"""").find(cargo)?.groupValues?.get(1)
            ?: error("no version in Cargo.toml")
    }
val versionParts: List<Int> =
    Regex("""(\d+)\.(\d+)\.(\d+)""")
        .matchEntire(imkrVersion)
        ?.groupValues
        ?.drop(1)
        ?.map(String::toInt)
        ?.takeIf { (_, minor, patch) -> minor < 1000 && patch < 1000 }
        ?: error("imkrVersion must be MAJOR.MINOR.PATCH with MINOR and PATCH below 1000, not \"$imkrVersion\"")

/**
 * Debug builds only: the base URL the in-app update downloads from
 * (`-PimkrUpdateBase=https://localhost:8443`), to try an update against a
 * local server with debug-signed APKs. Empty: GitHub. The release build
 * never reads it (src/release/), and build.sh checks its APK for that.
 */
val updateBase: String = providers.gradleProperty("imkrUpdateBase").orNull.orEmpty()

/**
 * The release key, from the environment (never from a file in the repository
 * or a command line): ANDROID_KEYSTORE_FILE is the path of the decoded
 * keystore, the other three are the GitHub secrets of the same names. With
 * none of them the release APK stays unsigned (app-release-unsigned.apk) —
 * forks, pull requests, local builds. With only some, the build fails: a
 * half-configured release must not pass as a signed one.
 */
val releaseKey: Map<String, String> =
    listOf("ANDROID_KEYSTORE_FILE", "ANDROID_KEYSTORE_PASSWORD", "ANDROID_KEY_ALIAS", "ANDROID_KEY_PASSWORD")
        .associateWith { providers.environmentVariable(it).orNull.orEmpty() }
        .also { key ->
            val missing = key.filterValues(String::isEmpty).keys
            check(missing.isEmpty() || missing.size == key.size) { "release signing: $missing not set" }
        }.filterValues(String::isNotEmpty)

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
        // 0.21.156 is 21156: a later imkr always has a higher code.
        versionCode = versionParts.let { (major, minor, patch) -> major * 1_000_000 + minor * 1_000 + patch }
        versionName = imkrVersion
        resValue("string", "app_version", imkrVersion)

        // Only the architectures build.sh builds the Rust core for: a device
        // outside them would install the app and crash at the first call.
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildFeatures {
        compose = true
        // R.string.app_version, compared with the machine's imkr. A resource,
        // not BuildConfig: detekt's type resolution does not see BuildConfig.
        resValues = true
    }

    if (releaseKey.isNotEmpty()) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseKey.getValue("ANDROID_KEYSTORE_FILE"))
                storePassword = releaseKey.getValue("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = releaseKey.getValue("ANDROID_KEY_ALIAS")
                keyPassword = releaseKey.getValue("ANDROID_KEY_PASSWORD")
            }
        }
    }

    testOptions {
        // Robolectric runs the Compose UI tests on the JVM with the app's resources.
        unitTests.isIncludeAndroidResources = true
        unitTests.all { test ->
            // Screenshot tests compare with the PNGs in src/test/screenshots;
            // `-Pscreenshots=record` draws them anew, to look at and commit.
            val record = providers.gradleProperty("screenshots").orNull == "record"
            test.systemProperty(if (record) "roborazzi.test.record" else "roborazzi.test.verify", "true")
            // A failed test is named in the log with its whole stack trace, also under
            // build.sh's --quiet: otherwise CI says only "1 failed".
            test.testLogging {
                quiet {
                    events(TestLogEvent.FAILED)
                    exceptionFormat = TestExceptionFormat.FULL
                }
                events(TestLogEvent.FAILED)
                exceptionFormat = TestExceptionFormat.FULL
            }
        }
    }

    buildTypes {
        debug {
            resValue("string", "update_base", updateBase)
        }
        release {
            optimization {
                enable = true // R8: code and resource shrinking
            }
            if (releaseKey.isNotEmpty()) signingConfig = signingConfigs.getByName("release")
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
    // UnifiedPush (Apache-2.0): notifications through a distributor such as
    // ntfy, without Google Play Services. Brings Tink (Apache-2.0) for WebPush.
    implementation("org.unifiedpush.android:connector:3.3.6")
    implementation(project(":core"))

    testImplementation(bom)
    testImplementation("junit:junit:4.13.2")
    // The connector's own decryption (Tink, Apache-2.0) opens what the machine encrypts in
    // WebPushTest: the version the connector brings at runtime, now also to compile the test.
    testImplementation("com.google.crypto.tink:tink:1.24.0")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.11.0")
    testImplementation("org.robolectric:robolectric:4.18.1")
    // ViewModelScenario.recreate(): Android ending the app in the background, saved state and all.
    testImplementation("androidx.lifecycle:lifecycle-viewmodel-testing:2.11.1")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    // ui-test brings Espresso 3.5, which calls InputManager.getInstance(),
    // gone from the Android versions Robolectric runs: every UI test failed.
    testImplementation("androidx.test.espresso:espresso-core:3.7.0")
    // Screenshot tests under Robolectric (Apache-2.0).
    testImplementation("io.github.takahirom.roborazzi:roborazzi:1.81.0")
    testImplementation("io.github.takahirom.roborazzi:roborazzi-compose:1.81.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
