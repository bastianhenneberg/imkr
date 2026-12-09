#!/bin/sh
# Builds the Rust core for Android, generates its Kotlin bindings, runs the
# app's gates and builds the APKs. Arguments: Gradle tasks instead of those.
#
# Needs: rustup with the Android targets, cargo-ndk, the Android SDK and NDK,
# a JDK 21. TOOLS points to where they live if not on PATH.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
TOOLS=${TOOLS:-$HOME/.local/share/android-tools}
if [ -d "$TOOLS/cargo" ]; then
    export RUSTUP_HOME="$TOOLS/rustup" CARGO_HOME="$TOOLS/cargo"
    PATH="$TOOLS/cargo/bin:$PATH"
fi
[ -d "$TOOLS/jdk21" ] && export JAVA_HOME="$TOOLS/jdk21"
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}

gen="$here/core/build/generated"
# Its own target directory: this toolchain is not the one that builds imkr,
# and sharing one would make each throw the other's build away.
export CARGO_TARGET_DIR="$root/target/android"
cd "$root"
cargo ndk -t arm64-v8a -t x86_64 -o "$gen/jniLibs" build --release -p imkr-mobile
# The bindings are read from a host debug build: the release profile strips
# symbols, and with them the metadata UniFFI reads.
cargo build -q -p imkr-mobile --lib
cargo run -q -p imkr-mobile-bindgen --bin uniffi-bindgen -- generate \
    --library "$CARGO_TARGET_DIR/debug/libimkr_mobile.so" \
    --language kotlin --out-dir "$gen/uniffi" --no-format

cd "$here"
# With no arguments: every gate, then the debug and the minified release APK.
# The same line runs in CI (.github/workflows/android.yml runs this script).
if [ $# -eq 0 ]; then
    set -- ktlintCheck detektMain detektTest lintRelease testDebugUnitTest \
        assembleDebug assembleRelease
fi
./gradlew --quiet "$@"
ls -la app/build/outputs/apk/*/*.apk
