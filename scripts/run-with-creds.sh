#!/usr/bin/env bash
# Launch the Onshape MCP server with credentials decrypted from a gpg file at
# start-up, for editor/IDE integrations where environment variables are awkward
# to set. Expects the decrypted plaintext to look like:
#
#   ONSHAPE_API_ENABLED=1
#   ONSHAPE_ACCESS_KEY=xxxxxxxx
#   ONSHAPE_SECRET_KEY=yyyyyyyy
#
# Configuration (all optional):
#   ONSHAPE_CREDS_GPG  path to the encrypted file (default: ~/.credentials/onshape.env.asc)
#   ONSHAPE_MCP_BIN  server binary (defaults to the release build, then onshape-mcp on PATH)
set -euo pipefail

CREDS_FILE="${ONSHAPE_CREDS_GPG:-$HOME/.credentials/onshape.env.asc}"
if [[ ! -f "$CREDS_FILE" ]]; then
  echo "onshape-mcp: credentials file not found: $CREDS_FILE" >&2
  exit 1
fi

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${ONSHAPE_MCP_BIN:-$REPO_DIR/rust/target/release/onshape-mcp}"
if [[ -z "${ONSHAPE_MCP_BIN:-}" && ! -x "$BIN" ]]; then
  BIN="onshape-mcp"
fi

set -a
# shellcheck disable=SC1090
eval "$(gpg --quiet --batch --decrypt "$CREDS_FILE")"
set +a

cd "$REPO_DIR"
exec "$BIN" "$@"
