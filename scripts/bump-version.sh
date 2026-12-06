#!/bin/sh
# Bump qBit's version, commit it and tag it, ready to push for a release.
#
# Usage: scripts/bump-version.sh <patch|minor|major|X.Y.Z>
#
# Sets the workspace version in Cargo.toml, refreshes Cargo.lock to match, commits both
# as `chore: bump to vX.Y.Z` and tags that commit `vX.Y.Z`. Nothing is pushed: pushing
# the tag starts the release workflow, so that's left for you to run, e.g.
#
#   git push origin main vX.Y.Z
#
# Run it on main with no uncommitted changes.
set -eu

cd "$(dirname "$0")/.."

usage() {
    echo "Usage: $0 <patch|minor|major|X.Y.Z>" >&2
    exit 1
}

[ "$#" -eq 1 ] || usage

branch="$(git branch --show-current)"
if [ "$branch" != "main" ]; then
    echo "Releases are bumped on main, but this is ${branch:-a detached HEAD}" >&2
    exit 1
fi
if [ -n "$(git status --porcelain)" ]; then
    echo "Commit or stash your changes first; the bump commit should hold only the version" >&2
    exit 1
fi

# The first `version = ` in Cargo.toml is [workspace.package]'s, which every crate uses.
current="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
case "$current" in
    *[!0-9.]* | "") echo "Couldn't read the current version from Cargo.toml (got '$current')" >&2; exit 1 ;;
esac
major="${current%%.*}"
rest="${current#*.}"
minor="${rest%%.*}"
patch="${rest#*.}"

case "$1" in
    patch) new="$major.$minor.$((patch + 1))" ;;
    minor) new="$major.$((minor + 1)).0" ;;
    major) new="$((major + 1)).0.0" ;;
    *)
        new="${1#v}"
        if ! echo "$new" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'; then
            usage
        fi
        ;;
esac

if [ "$new" = "$current" ]; then
    echo "qBit is already at v$current" >&2
    exit 1
fi
# The newer of the two sorts last; anything else would be a downgrade.
if [ "$(printf '%s\n%s\n' "$current" "$new" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)" != "$new" ]; then
    echo "v$new is older than the current v$current" >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/v$new" >/dev/null; then
    echo "Tag v$new already exists" >&2
    exit 1
fi

echo "Bumping qBit from v$current to v$new"

# Only the first match, so a dependency's `version = ` is never touched.
awk -v new="$new" '
    !done && /^version = "/ { print "version = \"" new "\""; done = 1; next }
    { print }
' Cargo.toml >Cargo.toml.tmp
mv Cargo.toml.tmp Cargo.toml

# Refresh only the workspace's own crates in Cargo.lock, leaving dependencies as they are.
cargo update --workspace --offline --quiet

git add Cargo.toml Cargo.lock
git commit --quiet -m "chore: bump to v$new"
git tag "v$new"

echo "Committed and tagged v$new. To release it, push both:"
echo
echo "    git push origin main v$new"
