#!/usr/bin/env bash
# The app's tests on an Android phone or emulator (docs/phones.md, "Order and
# tests"): builds the core for the device adb sees, makes the test's fixtures
# (tools/phone-test-fixtures.sh), and runs app/integration_test on it: the
# phone tests, then a vault that stays on the phone (counting what apps send
# off the phone meanwhile, where it has su). Needs what android-core.sh
# needs, plus Flutter and openssl. ANDROID_SERIAL picks the device.
#
# With PB_TEST_SERVER set to a test server on this computer
# (tools/test-server.sh, http://127.0.0.1:<port>), the phone reaches it
# through adb, and the test also signs in to it with a new account.
set -euo pipefail
cd "$(dirname "$0")/.."

serial=${ANDROID_SERIAL:-$(adb get-serialno)}
abi=$(adb -s "$serial" shell getprop ro.product.cpu.abi | tr -d '\r')
tools/android-core.sh build "$abi"

tools/phone-test-fixtures.sh

defines=()
if [ -n "${PB_TEST_SERVER:-}" ]; then
  port=${PB_TEST_SERVER##*:}
  # The phone's own 127.0.0.1:<port> reaches this computer's.
  adb -s "$serial" reverse "tcp:$port" "tcp:$port" > /dev/null
  email="phone-$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')@core.example.test"
  password="correct horse battery staple phone"
  # Its last line: a device of the account's that has signed in, which the
  # push test asks to sign in from (phone_test.dart).
  known=$(cd core && cargo run --locked --quiet --example test_account -- "$PB_TEST_SERVER" "$email" "$password" | tail -1)
  defines=(--dart-define="PB_TEST_SERVER=$PB_TEST_SERVER" --dart-define="PB_TEST_EMAIL=$email" --dart-define="PB_TEST_PASSWORD=$password"
    --dart-define="PB_TEST_KNOWN_DEVICE=${known% *}" --dart-define="PB_TEST_KNOWN_DEVICE_TYPE=${known#* }")
fi

# Android's log while the tests run, kept on this computer when
# PB_TEST_LOGCAT names a file: if the phone or emulator drops off adb in the
# middle, it's what's left to read (CI prints it).
if [ -n "${PB_TEST_LOGCAT:-}" ]; then
  adb -s "$serial" logcat -c || true
  adb -s "$serial" logcat -v time > "$PB_TEST_LOGCAT" 2>&1 &
  logcat=$!
  trap 'kill "$logcat" 2> /dev/null || true' EXIT
fi

cd app
# The phone tests; autofill_setup_test.dart is tools/android-autofill-test.sh's.
# Each test's own output: a summary alone says nothing about one that didn't
# finish.
flutter test integration_test/phone_test.dart -d "$serial" --reporter expanded ${defines[@]+"${defines[@]}"}

# A vault that stays on the phone, made and used with nothing sent. What
# counts is the kernel's own count of every packet an app's uid sends off the
# phone (iptables, through su: an emulator, or a phone with a userdebug
# build), none while the test runs. Packets to loopback aren't counted:
# that's how flutter test talks to the app (its VM service, through adb),
# which Android's own count for the app (TrafficStats) takes in with the
# rest, so that count changes whatever the app does. A name lookup counts
# too: Android's resolver sends it as the app's uid. su rather than adb root,
# which restarts adb under flutter test (on Android 10's emulator, flutter
# test then never reached the app). Where there's no su, it says so, and the
# test still runs.
a() { adb -s "$serial" "$@"; }
counting=
if a shell su 0 id 2> /dev/null | grep -q "uid=0"; then
  for tables in iptables ip6tables; do
    a shell su 0 "$tables" -N pb_sent
    a shell su 0 "$tables" -I OUTPUT -m owner --uid-owner 10000-99999 '!' -o lo -j pb_sent
    # Where the kernel can log them, each one, for what went where.
    a shell su 0 "$tables" -A pb_sent -j LOG --log-prefix pb-sent: > /dev/null 2>&1 || true
  done
  counting=1
else
  echo "There's no su on this phone: what the vault test sends isn't counted." >&2
fi
vault=0
flutter test integration_test/local_vault_test.dart -d "$serial" --reporter expanded --dart-define=PB_MUTATION=P2 || vault=$?
if [ -n "$counting" ]; then
  read -r packets bytes < <( (a shell su 0 iptables -L OUTPUT -v -x -n; a shell su 0 ip6tables -L OUTPUT -v -x -n) \
    | awk '$3 == "pb_sent" { packets += $1; bytes += $2 } END { print packets + 0, bytes + 0 }')
  if [ "$packets" = 0 ]; then
    echo "Nothing left the phone from an app while the vault test ran (iptables: 0 packets, loopback aside)."
  else
    echo "Apps sent $packets packets ($bytes bytes) off the phone while the vault test ran:" >&2
    (a shell su 0 dmesg 2> /dev/null | grep "pb-sent:" | tail -20 >&2) || true
    vault=1
  fi
  for tables in iptables ip6tables; do
    a shell su 0 "$tables" -D OUTPUT -m owner --uid-owner 10000-99999 '!' -o lo -j pb_sent || true
    a shell su 0 "$tables" -F pb_sent || true
    a shell su 0 "$tables" -X pb_sent || true
  done
fi
# Then beside accounts in the account menu, five in all. Its sample accounts
# sync as they open, so it isn't counted.
menu=0
flutter test integration_test/local_vault_menu_test.dart -d "$serial" --reporter expanded || menu=$?
[ "$vault" = 0 ] && [ "$menu" = 0 ]
