#!/usr/bin/env bash
# Talks to Google Play through the Play Developer API: uploads an Android App Bundle to a track, or
# reports the highest build number Play has ever been given. Every request leaves through
# the-scarface-bridge's ExpressVPN exit: the Mac mini's home IP never reaches Google, and a dead
# exit fails the call instead of going direct. Plain curl, since the bridge speaks only SOCKS,
# which no Node uploader can use, and so that the Play key stays out of third-party code. The key
# and token never reach argv: guests on the Mac mini can read `ps`.
#   PLAY_SERVICE_ACCOUNT_JSON='{...}' bash tool/play_upload.sh <file.aab> <release name> <track>
#   PLAY_SERVICE_ACCOUNT_JSON='{...}' bash tool/play_upload.sh --max-code
# The track comes from the PLAY_TRACK repo variable (docs/release.md): `internal` (the team's
# testers only, the default), `alpha`, `beta` or `production` (Google reviews it). Only a production
# upload may restart a review that is already running; see the commit below.
# Ported from BodoVPN's tool/play_upload.sh; only the package and the tracks differ.
set -euo pipefail

package=com.bybodo.bododownload
proxy="${PLAY_PROXY:-socks5h://127.0.0.1:1080}"
token_url=https://oauth2.googleapis.com/token
api=https://androidpublisher.googleapis.com
edits="$api/androidpublisher/v3/applications/$package/edits"
uploads="$api/upload/androidpublisher/v3/applications/$package/edits"
usage="usage: play_upload.sh <file.aab> <release name> <internal|alpha|beta|production>, or play_upload.sh --max-code"

if [ "${1:-}" = --max-code ]; then
  mode=max-code
else
  mode=upload
  bundle="${1:?$usage}"
  name="${2:?$usage}"
  track="${3:?$usage}"
  case "$track" in
    production | internal | alpha | beta) ;;
    *)
      echo "No track $track: $usage" >&2
      exit 1
      ;;
  esac
  [ -f "$bundle" ] || {
    echo "No bundle at $bundle" >&2
    exit 1
  }
fi
[ -n "${PLAY_SERVICE_ACCOUNT_JSON:-}" ] || {
  echo "PLAY_SERVICE_ACCOUNT_JSON is not set" >&2
  exit 1
}

base64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
account() { jq -rn --arg field "$1" 'env.PLAY_SERVICE_ACCOUNT_JSON | fromjson | .[$field]'; }

# One call to Google, whose error text goes to stderr: a piped jq would swallow it.
google() {
  local body
  if ! body="$(curl --silent --show-error --fail-with-body --proxy "$proxy" --retry 3 \
    --max-time 900 "$@")"; then
    echo "Google Play answered: $body" >&2
    return 1
  fi
  printf '%s' "$body"
}

play() {
  local method="$1"
  shift
  printf 'header = "Authorization: Bearer %s"\n' "$token" |
    google --config - --request "$method" "$@"
}

# The OAuth 2.0 flow for service accounts: a signed JWT, traded for an access token.
now="$(date +%s)"
header="$(printf '{"alg":"RS256","typ":"JWT"}' | base64url)"
claims="$(jq -cn --arg iss "$(account client_email)" --arg aud "$token_url" --argjson now "$now" \
  '{iss: $iss, scope: "https://www.googleapis.com/auth/androidpublisher", aud: $aud,
    iat: $now, exp: ($now + 3600)}' | base64url)"
signature="$(printf '%s.%s' "$header" "$claims" |
  openssl dgst -sha256 -sign <(account private_key) | base64url)"
assertion="$header.$claims.$signature"
token="$(printf '%s' "$assertion" | google \
  --data-urlencode 'grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer' \
  --data-urlencode 'assertion@-' "$token_url" | jq -er .access_token)"

# An edit changes nothing until its commit, so a failure anywhere below leaves Play as it was.
edit="$(play POST --header 'Content-Type: application/json' --data '{}' "$edits" | jq -er .id)"

# Every build number Play holds, on any track or none: a bundle or APK keeps its number for good,
# so the next upload must go past all of them. The look-only edit is thrown away.
if [ "$mode" = max-code ]; then
  bundles="$(play GET "$edits/$edit/bundles")"
  apks="$(play GET "$edits/$edit/apks")"
  play DELETE "$edits/$edit" > /dev/null
  jq -rn --argjson bundles "$bundles" --argjson apks "$apks" \
    '[($bundles.bundles // [])[].versionCode, ($apks.apks // [])[].versionCode] | max // 0'
  exit 0
fi

code="$(play POST --header 'Content-Type: application/octet-stream' --upload-file "$bundle" \
  "$uploads/$edit/bundles?uploadType=media" | jq -er .versionCode)"
release="$(jq -cn --arg track "$track" --arg name "$name" --arg code "$code" \
  '{track: $track, releases: [{name: $name, versionCodes: [$code], status: "completed"}]}')"
play PUT --header 'Content-Type: application/json' --data "$release" \
  "$edits/$edit/tracks/$track" > /dev/null
# A commit sends for review every change the Console holds, not just this edit's, and by default
# cancels a review already running to resubmit it all. A production build supersedes what is in
# review, so it does that. A testing build must never: alone it lands beside a running review,
# but with Console changes waiting Play would have to cancel the review, so the upload stops.
case "$track" in
  production) in_review=CANCEL_IN_REVIEW_AND_SUBMIT ;;
  *) in_review=ERROR_IF_IN_REVIEW ;;
esac
commit="$edits/$edit:commit?changesInReviewBehavior=$in_review"
# While the Console holds changes only a person can send (a rejected app, managed publishing),
# Play refuses to send an edit for review by itself. Then the commit asks it to wait for the
# Console's "Send for review", which is the only way those changes ever leave.
waiting=""
if ! refused="$(play POST --data '' "$commit" 2>&1 > /dev/null)"; then
  if [[ "$refused" == *CHANGES_ALREADY_IN_REVIEW* || "$refused" == *"already have changes in review"* ]]; then
    play DELETE "$edits/$edit" > /dev/null || true
    echo "Google Play is reviewing other changes, and committing $name now would cancel that" >&2
    echo "review to resubmit it with the changes waiting in the Play Console. Nothing changed;" >&2
    echo "run this again once the review ends, or send the Console's waiting changes first." >&2
    exit 1
  fi
  if [[ "$refused" != *changesNotSentForReview* ]]; then
    echo "$refused" >&2
    exit 1
  fi
  play POST --data '' "$commit&changesNotSentForReview=true" > /dev/null
  waiting=", waiting for Send for review in the Play Console"
fi

echo "Google Play has $name (build $code) on the $track track$waiting."
