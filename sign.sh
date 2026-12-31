#!/bin/sh
# Signs the programs that GitHub built for a version. release.sh does this by itself; run ./sign.sh 1.2.0 if that was interrupted.
# Commander only installs an update with this signature. The key is only on this PC, so a stolen GitHub account isn't enough
# to send one out. If the key is lost, nobody can update any more and everyone has to install Commander again: keep a copy.
set -e
cd "$(dirname "$0")"
repo=GhostfazeRel/commander
key="${COMMANDER_KEY:-$HOME/.local/share/commander-signing/key.pem}"
version="$1"
[ -n "$version" ] || { echo "Usage: ./sign.sh VERSION"; exit 1; }
commit="$(git rev-parse "v$version^{commit}")"
public="$(openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | base64)"
git show "$commit:src/server.rs" | grep -qF "None => \"$public\"" || { echo "This key is not the one that Commander $version checks."; exit 1; }

echo "Waiting for GitHub to test and build it, about 25 minutes. Keep this PC on until it is signed."
while :; do
    # Only a run of exactly our own commit counts.
    run="$(gh run list -R "$repo" --workflow build.yml --branch "v$version" --commit "$commit" --json databaseId --jq '.[0].databaseId // empty' || true)"
    state=""
    [ -z "$run" ] || state="$(gh api "repos/$repo/actions/runs/$run/jobs" --jq '[.jobs[] | select(.name | startswith("test")) | .conclusion // "running"] | unique | join(" ")' || true)"
    case "$state" in
        success) break ;;
        *failure* | *cancelled* | *timed_out*) echo "The tests failed, so nothing is signed: https://github.com/$repo/actions/runs/$run"; exit 1 ;;
    esac
    sleep 30
done

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
gh run download "$run" -R "$repo" --dir "$work/built"
mkdir "$work/signed"
for name in commander-linux-x86_64 commander-server-linux-x86_64 commander-windows-x86_64.exe commander-server-windows-x86_64.exe; do
    file="$(find "$work/built" -type f -name "$name")"
    [ -f "$file" ] || { echo "GitHub didn't build $name."; exit 1; }
    printf 'commander update\n%s\n%s\n%s\n' "$name" "$version" "$(sha256sum "$file" | cut -d' ' -f1)" > "$work/note"
    openssl pkeyutl -sign -rawin -inkey "$key" -in "$work/note" | base64 -w0 > "$work/signed/$name.sig"
done
# Only a draft: GitHub adds the programs and publishes it when it is time.
gh release view "v$version" -R "$repo" > /dev/null 2>&1 || gh release create "v$version" -R "$repo" --draft --verify-tag --title "Commander $version" --notes ""
gh release upload "v$version" -R "$repo" --clobber "$work"/signed/*.sig
echo "Signed. GitHub publishes it by itself now, this PC can be off."
