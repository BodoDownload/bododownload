#!/usr/bin/env bash
set -euo pipefail

fail() {
  printf '::error::%s\n' "$1" >&2
  exit 1
}

apk=${1:-}
[[ -f $apk && -s $apk ]] || fail 'The Android smoke APK is missing or empty.'
[[ ${ANDROID_SERIAL:-} =~ ^emulator-[0-9]+$ ]] || fail 'An Android emulator serial is required.'

package=com.bododownload.client
launcher="$package/.MainActivity"
if [[ ${BODO_TESTER:-false} == true ]]; then
  package+=.dev
  launcher="$package/com.bododownload.client.MainActivity"
fi
launcher_full="$package/com.bododownload.client.slint.DownloadActivity"

device() {
  adb -s "$ANDROID_SERIAL" "$@"
}

# macOS has no timeout(1): perl's alarm stands in for it there.
with_timeout() {
  local seconds=$1
  shift
  if command -v timeout >/dev/null; then
    timeout "${seconds}s" "$@"
  else
    perl -e 'alarm shift; exec @ARGV' "$seconds" "$@"
  fi
}

diagnostics() {
  local status=$?
  if (( status == 0 )); then
    return
  fi
  echo '::group::BodoDownload Android launch diagnostics'
  device shell dumpsys activity activities |
    awk '/topResumedActivity|mResumedActivity|com[.]bododownload[.]client/' || true
  device logcat -b crash -d -t 100 || true
  device logcat -b main -b system -d -t 300 |
    awk '/com[.]bododownload[.]client|AndroidRuntime|RustStdoutStderr|Tauri|tauri/' || true
  echo '::endgroup::'
  return "$status"
}
trap diagnostics EXIT

foreground_pid() {
  local pid activities
  pid="$(device shell pidof "$package" | tr -d '\r')" || return 1
  [[ $pid =~ ^[0-9]+$ ]] || return 1
  activities="$(device shell dumpsys activity activities)" || return 1
  awk -v short="$launcher" -v full="$launcher_full" -v relative="$package/.slint.DownloadActivity" '
    /topResumedActivity=/ {
      has_top = 1
      if (index($0, " " short " ") || index($0, " " full " ") || index($0, " " relative " ")) top = 1
    }
    /mResumedActivity[:=]/ {
      if (index($0, " " short " ") || index($0, " " full " ") || index($0, " " relative " ")) resumed = 1
    }
    END { exit !(has_top ? top : resumed) }
  ' <<< "$activities" || return 1
  printf '%s\n' "$pid"
}

device logcat -b main -b system -b crash -c
device install -g "$apk"
device shell input keyevent KEYCODE_WAKEUP
device shell wm dismiss-keyguard
launch="$(with_timeout 30 adb -s "$ANDROID_SERIAL" shell am start -S -W -n "$launcher")" ||
  fail 'Android did not finish launching BodoDownload.'
printf '%s\n' "$launch"
if ! awk '/^Status: ok\r?$/ { launched = 1 } END { exit !launched }' <<< "$launch"; then
  fail 'Android did not report a successful launch for MainActivity.'
fi

pid=''
for (( attempt = 0; attempt < 15; attempt++ )); do
  if pid="$(foreground_pid)"; then
    break
  fi
  sleep 1
done
[[ -n $pid ]] || fail 'BodoDownload never reached the foreground with a live process.'

for (( elapsed = 0; elapsed < 5; elapsed++ )); do
  sleep 1
  observed="$(foreground_pid)" || fail 'BodoDownload left the foreground during startup.'
  [[ $observed == "$pid" ]] || fail 'The BodoDownload process restarted during startup.'
done
crash_log="$(device logcat -b crash -d -t 300)"
if awk -v package="$package" '
  index($0, "Process: " package ",") || index($0, ">>> " package " <<<") {
    crashed = 1
  }
  END { exit !crashed }
' <<< "$crash_log"; then
  fail 'Android recorded a BodoDownload crash during startup.'
fi
printf 'BodoDownload MainActivity remained in the foreground (PID %s).\n' "$pid"
