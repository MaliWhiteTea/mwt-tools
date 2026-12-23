#!/usr/bin/env bash
# Installs the app on an emulator and checks that its first screen opens. The
# screen only appears after the Rust library has started, so that is covered.
# For GitHub's Linux runners. Usage: android_start.sh <unsigned apk>
set -euo pipefail
apk=$1
sdk=$ANDROID_HOME
image="system-images;android-35;google_apis;x86_64"
work=$(mktemp -d)
export PATH="$sdk/platform-tools:$sdk/emulator:$sdk/cmdline-tools/latest/bin:$PATH"

# A key for this test only. The real one never leaves the owner's computer.
keytool -genkeypair -keystore "$work/test.jks" -storepass testtest -alias test -dname CN=test -keyalg RSA -validity 2 2>/dev/null
"$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)/apksigner" sign --ks "$work/test.jks" --ks-pass pass:testtest --out "$work/app.apk" "$apk"

sudo chmod 666 /dev/kvm
yes | sdkmanager --install "$image" emulator platform-tools >/dev/null
echo no | avdmanager create avd --name test --package "$image" --device pixel_6 >/dev/null
emulator -avd test -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect >"$work/emulator.log" 2>&1 &
trap 'adb emu kill >/dev/null 2>&1 || true' EXIT
timeout 300 adb wait-for-device shell 'until [ "$(getprop sys.boot_completed)" = 1 ]; do sleep 2; done'

adb install "$work/app.apk"
adb logcat -c
adb shell am start -W -n com.maliwhitetea.mwttools/.MainActivity
for _ in $(seq 30); do
  adb shell uiautomator dump /sdcard/screen.xml >/dev/null 2>&1 || true
  if adb shell cat /sdcard/screen.xml 2>/dev/null | grep -q "Bilgisayarını eşle"; then
    echo "The first screen opened."
    exit 0
  fi
  sleep 3
done
adb logcat -d -t 300
echo "The first screen did not open." >&2
exit 1
