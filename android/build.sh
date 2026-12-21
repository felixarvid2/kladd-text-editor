#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
bt=${BUILD_TOOLS:-${ANDROID_HOME}/build-tools/35.0.0}
sdk=${ANDROID_JAR:-${ANDROID_HOME}/platforms/android-35/android.jar}
version=$(awk -F'"' '/^version =/ {print $2;exit}' ../Cargo.toml)
IFS=. read -r major minor patch <<< "$version"
code=$((major*1000000+minor*1000+patch))
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
mkdir -p "$out"/{classes,drawable,test}
cp ../packaging/icons/256/kladd.png "$out/drawable/"
"$bt/aapt2" compile --dir res -o "$out/res.zip"
"$bt/aapt2" compile "$out/drawable/kladd.png" -o "$out"
"$bt/aapt2" link -I "$sdk" --manifest AndroidManifest.xml --java "$out" \
    --version-name "$version" --version-code "$code" -o "$out/base.apk" "$out/res.zip" "$out"/*.flat
javac --release 8 -Xlint:-options -encoding UTF-8 -cp "$sdk" -d "$out/classes" src/*.java "$out/se/kladd/editor/R.java"
javac --release 8 -Xlint:-options -encoding UTF-8 -cp "$out/classes" -d "$out/test" test/*.java
java -ea -cp "$out/classes:$out/test" se.kladd.editor.TextTest
"$bt/d8" --min-api 26 --lib "$sdk" --output "$out" "$out"/classes/se/kladd/editor/*.class
(cd "$out" && zip -q base.apk classes.dex)
"$bt/zipalign" -f 4 "$out/base.apk" "$out/aligned.apk"
apk="../target/Kladd-$version.apk"
mkdir -p ../target
"$bt/apksigner" sign --ks "${KLADD_KEYSTORE:?}" --ks-pass env:KLADD_PASSWORD --out "$apk" "$out/aligned.apk"
"$bt/apksigner" verify --verbose --print-certs "$apk"
"$bt/aapt" dump badging "$apk" | sed -n "1,10p"
