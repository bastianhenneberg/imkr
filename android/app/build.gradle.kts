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
    }
}

dependencies {
    val bom = platform("androidx.compose:compose-bom:2026.09.00")
    implementation(bom)
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation(project(":core"))
}
