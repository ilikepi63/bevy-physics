#!/usr/bin/env bash
# Build the release APK and upload it to Google Drive (folder "BevyMMO" in My
# Drive). Re-runs replace the same Drive file, so its link stays the same.
#
# One-time setup:  gcloud auth login --enable-gdrive-access
# Usage:           scripts/publish-apk.sh [--no-build]
# Env:             DRIVE_FOLDER (default BevyMMO)
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
APK="$ROOT/fyrox-client/target/release/apk/executor-android.apk"
FOLDER_NAME="${DRIVE_FOLDER:-BevyMMO}"
FILE_NAME="executor-android.apk"
APK_MIME="application/vnd.android.package-archive"
API=https://www.googleapis.com/drive/v3
UPLOAD=https://www.googleapis.com/upload/drive/v3

if [[ "${1:-}" != "--no-build" ]]; then
  echo "==> Bundling data/ into the APK assets"
  rm -rf "$ROOT/fyrox-client/executor-android/assets/data"
  cp -r "$ROOT/fyrox-client/data" "$ROOT/fyrox-client/executor-android/assets/data"
  echo "==> Building release APK"
  (cd "$ROOT/fyrox-client/executor-android" &&
    ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}" \
    ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-$HOME/android-ndk/android-ndk-r27d}" \
    cargo apk build --release --target aarch64-linux-android)
fi
[[ -f "$APK" ]] || { echo "APK not found: $APK" >&2; exit 1; }

TOKEN=$(gcloud auth print-access-token)
AUTH=(-H "Authorization: Bearer $TOKEN")

# Id of the first non-trashed file matching a Drive query (empty if none).
find_id() {
  curl -sSf "${AUTH[@]}" -G "$API/files" \
    --data-urlencode "q=$1 and trashed=false" \
    --data-urlencode "fields=files(id)" | jq -r '.files[0].id // empty'
}

echo "==> Locating Drive folder '$FOLDER_NAME'"
FOLDER_ID=$(find_id "name='$FOLDER_NAME' and mimeType='application/vnd.google-apps.folder' and 'root' in parents")
if [[ -z "$FOLDER_ID" ]]; then
  FOLDER_ID=$(curl -sSf "${AUTH[@]}" -H "Content-Type: application/json" \
    -d "{\"name\":\"$FOLDER_NAME\",\"mimeType\":\"application/vnd.google-apps.folder\"}" \
    "$API/files?fields=id" | jq -r .id)
  echo "    created ($FOLDER_ID)"
fi

# Resumable upload (the APK is far over the 5 MB single-request limit):
# replace the existing file in place, or create it on the first run.
FILE_ID=$(find_id "name='$FILE_NAME' and '$FOLDER_ID' in parents")
if [[ -n "$FILE_ID" ]]; then
  echo "==> Replacing existing $FILE_NAME ($FILE_ID)"
  METHOD=PATCH; URL="$UPLOAD/files/$FILE_ID?uploadType=resumable"; META='{}'
else
  echo "==> Uploading new $FILE_NAME"
  METHOD=POST; URL="$UPLOAD/files?uploadType=resumable"
  META="{\"name\":\"$FILE_NAME\",\"parents\":[\"$FOLDER_ID\"]}"
fi
SESSION=$(curl -sSf -D - -o /dev/null -X "$METHOD" "${AUTH[@]}" \
  -H "Content-Type: application/json; charset=UTF-8" \
  -H "X-Upload-Content-Type: $APK_MIME" \
  -d "$META" "$URL" | grep -i '^location:' | cut -d' ' -f2 | tr -d '\r')
ID=$(curl -sSf -X PUT "${AUTH[@]}" -H "Content-Type: $APK_MIME" \
  --data-binary @"$APK" "$SESSION" | jq -r .id)

echo "==> Done ($(du -h "$APK" | cut -f1)): https://drive.google.com/file/d/$ID/view"
