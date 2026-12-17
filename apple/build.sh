#!/bin/sh
# Builds the Rust core for the iOS simulator, generates its Swift bindings,
# runs the app's gates and its tests in a simulator of its own:
#   swift-format lint, the app built with warnings as errors, the unit tests
#   (the snapshot tests among them write the screens to build/snapshots) and
#   the UI tests, which pair with a private imkr world (testworld.py).
# Arguments: xcodebuild actions instead of `test` (e.g. `build`).
#
# Needs: macOS with Xcode (xcode-select may point at the Command Line Tools:
# DEVELOPER_DIR is taken from /Applications/Xcode.app then), rustup with the
# target aarch64-apple-ios-sim, imkr on PATH for the test world (IMKR_BIN
# names another), git and network for XcodeGen's first build.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
# The app's deployment target (project.yml): the core is built for it too,
# or the linker warns about objects built for a newer iOS.
export IPHONEOS_DEPLOYMENT_TARGET=17.0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# Its own target directory: this toolchain is not the one that builds imkr.
export CARGO_TARGET_DIR="$root/target/apple"
build="$here/build"
core="$here/Core"
mkdir -p "$build"

echo "== swift-format lint"
xcrun swift-format lint --strict --recursive --configuration "$here/.swift-format" \
    "$here/App" "$here/Tests" "$here/UITests" "$core/Package.swift"

echo "== core for the simulator, and its Swift bindings"
cd "$root"
cargo build -q --release -p imkr-mobile --target aarch64-apple-ios-sim
# The bindings are read from a host debug build: the release profile strips
# symbols, and with them the metadata UniFFI reads.
cargo build -q -p imkr-mobile --lib
gen="$build/generated"
rm -rf "${gen:?}"
cargo run -q -p imkr-mobile-bindgen --bin uniffi-bindgen -- generate \
    --library "$CARGO_TARGET_DIR/debug/libimkr_mobile.dylib" \
    --language swift --out-dir "$gen" --no-format
mkdir -p "$gen/headers" "$core/Sources/ImkrCore"
mv "$gen/imkr_mobileFFI.h" "$gen/headers/"
# The name Clang looks for in an XCFramework's headers.
mv "$gen/imkr_mobileFFI.modulemap" "$gen/headers/module.modulemap"
mv "$gen/imkr_mobile.swift" "$core/Sources/ImkrCore/imkr_mobile.swift"
rm -rf "${core:?}/ImkrMobileFFI.xcframework"
xcodebuild -quiet -create-xcframework \
    -library "$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/libimkr_mobile.a" \
    -headers "$gen/headers" -output "$core/ImkrMobileFFI.xcframework"

echo "== Xcode project (XcodeGen)"
# The app carries imkr's version, as the Android app's versionName: the list
# offers a newer machine's release by it (project.yml reads it).
IMKR_VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -n 1)
[ -n "$IMKR_VERSION" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
export IMKR_VERSION
xcodegen_version=2.49.1
xcodegen="$build/tools/XcodeGen-$xcodegen_version/.build/release/xcodegen"
if [ ! -x "$xcodegen" ]; then
    rm -rf "${build:?}/tools/XcodeGen-$xcodegen_version"
    git clone -q --depth 1 --branch "$xcodegen_version" \
        https://github.com/yonaskolb/XcodeGen "$build/tools/XcodeGen-$xcodegen_version"
    (cd "$build/tools/XcodeGen-$xcodegen_version" && swift build -q -c release --product xcodegen)
fi
"$xcodegen" generate --quiet --spec "$here/project.yml"

echo "== simulator"
# Its own device: other projects on this Mac boot theirs, and this script
# shuts down only the one it made.
device_name="imkr iPhone 18 Pro"
udid=$(xcrun simctl list devices available -j | python3 -c '
import json, sys
name = sys.argv[1]
for devices in json.load(sys.stdin)["devices"].values():
    for d in devices:
        if d["name"] == name:
            print(d["udid"])
            raise SystemExit' "$device_name")
if [ -z "$udid" ]; then
    udid=$(xcrun simctl create "$device_name" com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro)
fi
echo "$device_name: $udid"
# Each run starts as a fresh install: what an earlier run chose (notifications, their kinds) must not
# decide what a test sees.
xcrun simctl bootstatus "$udid" -b > /dev/null
if xcrun simctl get_app_container "$udid" dev.imkr.app > /dev/null 2>&1; then
    xcrun simctl uninstall "$udid" dev.imkr.app
fi

world_out="$build/testworld.out"
python3 "$here/testworld.py" > "$world_out" 2>&1 &
world=$!
cleanup() {
    kill "$world" 2>/dev/null || true
    wait "$world" 2>/dev/null || true
    xcrun simctl shutdown "$udid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM
link=""
for _ in $(seq 100); do
    link=$(sed -n 's/^LINK //p' "$world_out")
    links=$(sed -n 's/^LINKS //p' "$world_out")
    [ -n "$link" ] && break
    kill -0 "$world" 2>/dev/null || break
    sleep 0.2
done
if [ -z "$link" ]; then
    cat "$world_out"
    echo "the test world gave no pairing link" >&2
    exit 1
fi
head -n 1 "$world_out"

[ $# -eq 0 ] && set -- test
# The snapshot tests (Tests/SnapshotTests.swift) write the screens there, as PNGs.
snapshots="${TEST_RUNNER_IMKR_SNAPSHOTS:-$build/snapshots}"
rm -rf "${snapshots:?}"
mkdir -p "$snapshots"
export TEST_RUNNER_IMKR_SNAPSHOTS="$snapshots"
echo "== xcodebuild $*"
results="$build/tests.xcresult"
rm -rf "${results:?}"
# TEST_RUNNER_ variables reach the UI tests without the prefix.
status=0
TEST_RUNNER_IMKR_PAIR_LINK="$link" TEST_RUNNER_IMKR_PAIR_LINKS="$links" TEST_RUNNER_IMKR_VERSION="$IMKR_VERSION" \
    TEST_RUNNER_IMKR_OPEN_SESSION=work TEST_RUNNER_IMKR_OPEN_PROGRAM=cat \
    TEST_RUNNER_IMKR_TYPE="hello from the iPhone" \
    xcodebuild -quiet -project "$here/Imkr.xcodeproj" -scheme Imkr \
    -destination "id=$udid" -resultBundlePath "$results" "$@" || status=$?
if [ -d "$results" ]; then
    # Each failed test with its messages, then the counts.
    xcrun xcresulttool get test-results tests --path "$results" --compact | python3 -c '
import json, sys
def walk(node, path):
    if node.get("nodeType") == "Test Case" and node.get("result") == "Failed":
        print("FAILED " + "/".join(path + [node["name"]]))
        for child in node.get("children", []):
            if child.get("nodeType") == "Failure Message":
                print("    " + child["name"])
    for child in node.get("children", []):
        walk(child, path + ([node["name"]] if node.get("nodeType") in ("Test Suite", "Unit test bundle", "UI test bundle") else []))
for node in json.load(sys.stdin)["testNodes"]:
    walk(node, [])'
    xcrun xcresulttool get test-results summary --path "$results" --compact |
        python3 -c '
import json, sys
s = json.load(sys.stdin)
print("tests: %d passed, %d failed, %d skipped, %d expected failures" % (
    s["passedTests"], s["failedTests"], s["skippedTests"], s["expectedFailures"]))'
fi
exit "$status"
