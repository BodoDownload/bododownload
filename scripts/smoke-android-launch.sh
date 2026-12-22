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

foreground_instance() {
  local pid activities record
  pid="$(device shell pidof "$package" | tr -d '\r')" || return 1
  [[ $pid =~ ^[0-9]+$ ]] || return 1
  activities="$(device shell dumpsys activity activities)" || return 1
  record="$(awk -v short="$launcher" -v full="$launcher_full" -v relative="$package/.slint.DownloadActivity" '
    function activity() {
      if (match($0, /ActivityRecord[{][^ ]+/)) return substr($0, RSTART, RLENGTH)
      return ""
    }
    /topResumedActivity=/ {
      has_top = 1
      if (index($0, " " short " ") || index($0, " " full " ") || index($0, " " relative " ")) top = activity()
    }
    /mResumedActivity[:=]/ {
      if (index($0, " " short " ") || index($0, " " full " ") || index($0, " " relative " ")) resumed = activity()
    }
    END { print (has_top ? top : resumed) }
  ' <<< "$activities")" || return 1
  [[ -n $record ]] || return 1
  printf '%s %s\n' "$pid" "$record"
}

# Use the same intent as the home screen. Only the initial launch may stop the process.
launch_app() {
  with_timeout 30 adb -s "$ANDROID_SERIAL" shell am start "$@" -W \
    -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -f 0x10200000 -n "$launcher"
}

device logcat -b main -b system -b crash -c
device install -g "$apk"
device shell input keyevent KEYCODE_WAKEUP
device shell wm dismiss-keyguard
launch="$(launch_app -S)" ||
  fail 'Android did not finish launching BodoDownload.'
printf '%s\n' "$launch"
if ! awk '/^Status: ok\r?$/ { launched = 1 } END { exit !launched }' <<< "$launch"; then
  fail 'Android did not report a successful launch for MainActivity.'
fi

instance=''
for (( attempt = 0; attempt < 15; attempt++ )); do
  if instance="$(foreground_instance)"; then
    break
  fi
  sleep 1
done
[[ -n $instance ]] || fail 'BodoDownload never reached the foreground with a live process.'

for (( elapsed = 0; elapsed < 5; elapsed++ )); do
  sleep 1
  observed="$(foreground_instance)" || fail 'BodoDownload left the foreground during startup.'
  [[ $observed == "$instance" ]] || fail 'BodoDownload restarted during startup.'
done
# A second NativeActivity in the same process can fail to open the queue
# without crashing. Check the resumed activity itself after each quick return.
for key in BACK HOME; do
  device shell input keyevent "KEYCODE_$key"
  for (( attempt = 0; attempt < 30; attempt++ )); do
    if ! foreground_instance >/dev/null; then break; fi
    sleep 0.1
  done
  (( attempt < 30 )) || fail "$key did not background BodoDownload."
  launch_app || fail "Could not reopen after $key."
  for (( attempt = 0; attempt < 30; attempt++ )); do
    if observed="$(foreground_instance)"; then break; fi
    sleep 0.1
  done
  [[ $observed == "$instance" ]] || fail "Reopening after $key lost the original activity."
done

# A new text or display size must not recreate the activity, which stops downloads.
density="$(device shell wm density | awk 'NR == 1 { print $NF }' | tr -d '\r')"
[[ $density =~ ^[0-9]+$ ]] || fail 'Android did not report its display density.'
device logcat -b events -c
device shell settings put system font_scale 1.3
device shell wm density "$((density + 40))"
sleep 5
events="$(device logcat -b events -d)"
observed="$(foreground_instance)" || observed=''
device shell settings put system font_scale 1.0
device shell wm density reset
if awk -v package="$package" '
  /wm_relaunch/ && index($0, package "/") { relaunched = 1 }
  END { exit !relaunched }
' <<< "$events"; then
  fail 'A new text or display size recreated the BodoDownload activity.'
fi
[[ $observed == "$instance" ]] || fail 'A new text or display size closed BodoDownload.'

crash_log="$(device logcat -b crash -d -t 300)"
if awk -v package="$package" '
  index($0, "Process: " package ",") || index($0, ">>> " package " <<<") {
    crashed = 1
  }
  END { exit !crashed }
' <<< "$crash_log"; then
  fail 'Android recorded a BodoDownload crash during startup.'
fi
printf 'BodoDownload resumed its original activity after Back and Home (PID %s).\n' "${instance%% *}"
