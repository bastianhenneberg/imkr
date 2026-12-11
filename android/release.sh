#!/bin/sh
# Builds the signed release APK for imkr VERSION (the tag without its "v"):
# every gate of build.sh, then imkr-android.apk and imkr-android.apk.sha256
# in OUT (default: the current directory), and the signing certificate's
# SHA-256 in imkr-android.cert. .github/workflows/release.yml runs this on a
# tag; it runs the same way locally with a test key.
#
# The key comes from the environment, as GitHub's secrets of the same names:
#   ANDROID_KEYSTORE           the keystore (.jks or .p12), base64
#   ANDROID_KEYSTORE_PASSWORD
#   ANDROID_KEY_ALIAS
#   ANDROID_KEY_PASSWORD
# Without them this fails: a release APK is signed or not made. An unsigned
# build is build.sh's (app-release-unsigned.apk), never named imkr-android.apk.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
version=${1:?usage: release.sh VERSION [OUT]}
out=$(mkdir -p "${2:-.}" && cd "${2:-.}" && pwd)

for name in ANDROID_KEYSTORE ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD; do
    eval "value=\${$name:-}"
    [ -n "$value" ] || { echo "release.sh: $name is not set: no signed APK without the release key" >&2; exit 1; }
done

# The keystore lives only as long as this script, readable only by us.
keystore=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/imkr-release.XXXXXX")
trap 'rm -f "$keystore"' EXIT
chmod 600 "$keystore"
printf '%s' "$ANDROID_KEYSTORE" | base64 -d > "$keystore"
export ANDROID_KEYSTORE_FILE="$keystore"
# Read by app/build.gradle.kts as -PimkrVersion: versionName and versionCode.
export ORG_GRADLE_PROJECT_imkrVersion="$version"

"$here/build.sh"

apk="$here/app/build/outputs/apk/release/app-release.apk"
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)

# The APK says the version it was asked for, or it is not this release.
badging=$("$tools/aapt2" dump badging "$apk" | head -1)
echo "$badging"
case $badging in
    *" versionName='$version' "*) ;;
    *) echo "release.sh: the APK is not version $version" >&2; exit 1 ;;
esac

# Fails on an unsigned or broken APK; prints who signed it.
certs=$("$tools/apksigner" verify --verbose --print-certs "$apk")
echo "$certs"
# apksigner prints "Signer #1 certificate ..." locally and "V2 Signer: certificate ..."
# on GitHub's runners (another build-tools version); 0.21.156's release failed on the second.
digest=$(echo "$certs" | sed -n -E 's/^(Signer #1|V[0-9.]+ Signer:) certificate SHA-256 digest: //p' | head -1)
[ -n "$digest" ] || { echo "release.sh: no signing certificate in the APK" >&2; exit 1; }

cp "$apk" "$out/imkr-android.apk"
cd "$out"
sha256sum imkr-android.apk > imkr-android.apk.sha256
echo "$digest" > imkr-android.cert
cat imkr-android.apk.sha256
echo "signing certificate SHA-256: $digest"
