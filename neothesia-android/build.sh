#!/bin/sh
# Builds target/android/neothesia-remote.apk with nothing but a JDK and the Android SDK.
# Needs JAVA_HOME if the default java is not a full JDK, the android-35 platform
# and any build-tools from 35 up.
set -eu
PATH="${JAVA_HOME:+$JAVA_HOME/bin:}$PATH"

cd "$(dirname "$0")"
sdk="${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK}"
platform="$sdk/platforms/android-35/android.jar"
tools="$(ls -d "$sdk"/build-tools/* | sort -V | tail -n 1)"
out=../target/android
key="${ANDROID_KEYSTORE:-$HOME/.android/debug.keystore}"

rm -rf "$out"
mkdir -p "$out/res/drawable" "$out/classes" "$out/dex"

cp ../flatpak/com.github.polymeilex.neothesia.png "$out/res/drawable/icon.png"
"$tools/aapt2" compile --dir res -o "$out/res.zip"
"$tools/aapt2" compile --dir "$out/res" -o "$out/icon.zip"
"$tools/aapt2" link -I "$platform" --manifest AndroidManifest.xml --java "$out/gen" \
	-o "$out/unsigned.apk" "$out/res.zip" "$out/icon.zip"

find src "$out/gen" -name '*.java' > "$out/sources.txt"
javac --release 17 -Xlint:all,-options -classpath "$platform" -d "$out/classes" "@$out/sources.txt"
"$tools/d8" --release --min-api 26 --lib "$platform" --output "$out/dex" \
	$(find "$out/classes" -name '*.class')
(cd "$out/dex" && jar --update --file ../unsigned.apk --no-manifest classes.dex)

if [ ! -f "$key" ]; then
	mkdir -p "$(dirname "$key")"
	keytool -genkeypair -keystore "$key" -storepass android -keypass android \
		-alias androiddebugkey -dname 'CN=Android Debug,O=Android,C=US' \
		-keyalg RSA -keysize 2048 -validity 10000
fi
"$tools/zipalign" -f 4 "$out/unsigned.apk" "$out/aligned.apk"
"$tools/apksigner" sign --ks "$key" --ks-pass "pass:${ANDROID_KEYSTORE_PASSWORD:-android}" \
	--out "$out/neothesia-remote.apk" "$out/aligned.apk"
echo "Built target/android/neothesia-remote.apk"
