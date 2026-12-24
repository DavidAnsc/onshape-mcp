#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../rust"
version="$(cargo metadata --locked --no-deps --format-version 1 |
  jq -er '.packages[] | select(.name == "onshape-mcp") | .version')"

if [[ "$#" == 0 ]]; then
  printf '%s\n' "$version"
  exit
fi

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Expected a major.minor.patch version, got $version" >&2
  exit 1
fi
IFS=. read -r major minor patch <<< "$version"
case "$1" in
  major) next="$((major + 1)).0.0" ;;
  minor) next="$major.$((minor + 1)).0" ;;
  patch) next="$major.$minor.$((patch + 1))" ;;
  *) echo "Expected major, minor, or patch" >&2; exit 1 ;;
esac

if git rev-parse -q --verify "refs/tags/v$next" >/dev/null; then
  echo "Tag v$next already exists" >&2
  exit 1
fi

# Both files have one version in the onshape-mcp package section.
replace_version() {
  local file="$1" package="$2"
  local changed
  changed="$(awk -v package="$package" -v version="$next" '
    /^\[/ { in_package = package == "manifest" && $0 == "[package]" }
    $0 == "name = \"onshape-mcp\"" && package == "lock" { in_package = 1 }
    in_package && /^version = / { $0 = "version = \"" version "\""; count++ }
    { print }
    END { if (count != 1) exit 1 }
  ' "$file")"
  printf '%s\n' "$changed" > "$file"
}

replace_version Cargo.toml manifest
replace_version Cargo.lock lock
printf '%s\n' "$next"
