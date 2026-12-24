#!/usr/bin/env bash
# Installs the app on an emulator and checks that its first screen opens. The
# screen only appears after the Rust library has started, so that is covered.
# Then lets a build with a test key (see tests/update.py) update itself.
# For GitHub's Linux runners.
# Usage: android.sh <unsigned apk> <unsigned apk with the test key> <test key>
set -euo pipefail
apk=$1 test_apk=$2 key=$3
here=$(cd "$(dirname "$0")" && pwd)
sdk=$ANDROID_HOME
image="system-images;android-35;google_apis;x86_64"
work=$(mktemp -d)
export PATH="$sdk/platform-tools:$sdk/emulator:$sdk/cmdline-tools/latest/bin:$PATH"

# A key for this test only. The real one never leaves the owner's computer.
keytool -genkeypair -keystore "$work/test.jks" -storepass testtest -alias test -dname CN=test -keyalg RSA -validity 2 2>/dev/null
sign() { "$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)/apksigner" sign --ks "$work/test.jks" --ks-pass pass:testtest --out "$2" "$1"; }
sign "$apk" "$work/app.apk"
sign "$test_apk" "$work/test.apk"

# Otherwise the two tools below look for the device in different folders.
export ANDROID_AVD_HOME="$work/avd"
mkdir "$ANDROID_AVD_HOME"
sudo chmod 666 /dev/kvm
(yes || true) | sdkmanager --install "$image" emulator platform-tools >/dev/null
echo no | avdmanager create avd --name test --package "$image" --device pixel_6 >/dev/null
emulator -avd test -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect >"$work/emulator.log" 2>&1 &
trap 'adb emu kill >/dev/null 2>&1 || true' EXIT
timeout 300 adb wait-for-device shell 'until [ "$(getprop sys.boot_completed)" = 1 ]; do sleep 2; done' || { cat "$work/emulator.log"; exit 1; }

first_screen() {
  adb logcat -c
  adb shell am start -W -n com.maliwhitetea.mwttools/.MainActivity
  for _ in $(seq 30); do
    adb shell uiautomator dump /sdcard/screen.xml >/dev/null 2>&1 || true
    if adb shell cat /sdcard/screen.xml 2>/dev/null | grep -q "Bilgisayarını eşle"; then
      echo "The first screen opened."
      return
    fi
    sleep 3
  done
  adb logcat -d -t 300
  echo "The first screen did not open." >&2
  exit 1
}
adb install "$work/app.apk"
first_screen
adb uninstall com.maliwhitetea.mwttools
adb install "$work/test.apk"
first_screen
python3 -u "$here/android_update.py" "$key" "$work/test.apk" || { adb logcat -d -t 400; exit 1; }
