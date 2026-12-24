#!/usr/bin/env bash
set -euo pipefail

# Cargo calls this wrapper only for workspace targets, so dependencies run uninstrumented.
if [[ "${ONSHAPE_COVERAGE_WRAPPER:-}" == 1 ]]; then
  exec "$@" -C instrument-coverage
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT/rust"
export CARGO_TARGET_DIR="$ROOT/rust/target/coverage"
mkdir -p "$ROOT/rust/target"
export ONSHAPE_COVERAGE_WRAPPER=1
export RUSTC_WORKSPACE_WRAPPER="$ROOT/scripts/coverage.sh"
PROFILE_DIR="$(mktemp -d "$CARGO_TARGET_DIR-profiles.XXXXXX")"
trap 'rm -rf "$PROFILE_DIR"' EXIT
export LLVM_PROFILE_FILE="$PROFILE_DIR/%p-%m.profraw"

LLVM_COV="${LLVM_COV:-llvm-cov}"
LLVM_PROFDATA="${LLVM_PROFDATA:-llvm-profdata}"
MINIMUM="${1:-0}"

cargo test --locked --no-run --message-format=json > "$PROFILE_DIR/build.json"
cargo test --locked
"$LLVM_PROFDATA" merge -sparse "$PROFILE_DIR/"*.profraw -o "$PROFILE_DIR/merged.profdata"

objects=()
while IFS= read -r executable; do
  objects+=(-object "$executable")
done < <(jq -r 'select(.reason == "compiler-artifact" and .profile.test and .executable) | .executable' "$PROFILE_DIR/build.json")

report=("$CARGO_TARGET_DIR/debug/onshape-mcp" "${objects[@]}" -instr-profile "$PROFILE_DIR/merged.profdata" -ignore-filename-regex='/registry/|/rustc/|/lib/rustlib/|/tests/')
"$LLVM_COV" report "${report[@]}"
"$LLVM_COV" export -summary-only "${report[@]}" |
  jq -e --argjson minimum "$MINIMUM" '
    .data[0].totals.lines.percent as $coverage |
    if $coverage >= $minimum then true
    else error("Rust line coverage \($coverage)% is below \($minimum)%")
    end'
