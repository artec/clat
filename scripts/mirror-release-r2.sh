#!/usr/bin/env bash
# Mirror published assets verbatim. Promote only GitHub's current stable release.
set -euo pipefail
: "${R2_BUCKET:?}" "${R2_ENDPOINT:?}" "${GITHUB_REPOSITORY:?}" "${RELEASE_TAG:?}"
[[ "$RELEASE_TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

release() { gh release "$@" --repo "$GITHUB_REPOSITORY"; }
s3() { aws --endpoint-url "$R2_ENDPOINT" s3api "$@"; }
release view "$RELEASE_TAG" --json tagName,isDraft,isPrerelease,assets > release.json
jq -e --arg tag "$RELEASE_TAG" '.tagName == $tag and (.isDraft or .isPrerelease | not)' release.json >/dev/null
mkdir assets
release download "$RELEASE_TAG" -p latest.json -D assets
index=assets/latest.json
jq -ej '.payload' "$index" > payload
jq -ej '.signatures.cli' "$index" > cli.sig
jq -er '.signatures.desktop' "$index" | base64 -d > desktop.sig
base64 -d < "$root/desktop/updater.pub" > desktop.pub
minisign -Vm payload -p "$root/release/minisign.pub" -x cli.sig
minisign -Vm payload -p desktop.pub -x desktop.sig
jq -e --arg tag "$RELEASE_TAG" --slurpfile release release.json '
  ("v" + .version) == $tag and (.artifacts | length > 0)
  and (.artifacts | to_entries | all(
    (.key | startswith("clat-") and test("^[A-Za-z0-9._-]+$")) and
    (.value | test("^[0-9a-f]{64}$"))))
  and ((.artifacts | keys) + ["latest.json"] | sort) == ($release[0].assets | map(.name) | sort)
' payload >/dev/null

release download "$RELEASE_TAG" -p 'clat-*' -D assets
jq -r '.artifacts | to_entries[] | "\(.value)  \(.key)"' payload > checksums
(cd assets && sha256sum --check ../checksums)
for file in assets/clat-*; do
  key="clat/$RELEASE_TAG/${file##*/}"
  s3 put-object --bucket "$R2_BUCKET" --key "$key" --body "$file" >/dev/null
  s3 get-object --bucket "$R2_BUCKET" --key "$key" readback >/dev/null
  cmp "$file" readback
done

latest=$(release view --json tagName --jq .tagName)
if [[ "$latest" == "$RELEASE_TAG" ]]; then
  s3 put-object --bucket "$R2_BUCKET" --key clat/latest.json --body "$index" \
    --content-type application/json --cache-control 'no-cache' >/dev/null
  s3 get-object --bucket "$R2_BUCKET" --key clat/latest.json readback >/dev/null
  cmp "$index" readback
  echo "Published clat/latest.json for $RELEASE_TAG"
else
  echo "Mirrored $RELEASE_TAG. GitHub latest is $latest."
fi
