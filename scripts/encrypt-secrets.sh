#!/usr/bin/env bash
# Encrypt secrets.env -> secrets.enc.env with SOPS (age recipient from .sops.yaml).
# Usage: ./scripts/encrypt-secrets.sh [secrets.env] [secrets.enc.env]
set -euo pipefail

SECRETS_FILE="${1:-secrets.env}"
ENCRYPTED_FILE="${2:-secrets.enc.env}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

command -v sops >/dev/null 2>&1 || {
  echo "sops not found. Install: apt install sops age  (or see https://getsops.io)" >&2
  exit 1
}
[ -f "$SECRETS_FILE" ] || {
  echo "Plaintext '$SECRETS_FILE' not found. Copy secrets.env.example to secrets.env and fill it in locally." >&2
  exit 1
}
if [ -f "$ROOT_DIR/.sops.yaml" ] && grep -q "REPLACE_WITH_AGE_PUBLIC_KEY" "$ROOT_DIR/.sops.yaml"; then
  echo "Replace REPLACE_WITH_AGE_PUBLIC_KEY in .sops.yaml with your age1q... public key (age-keygen -p -o erza-age-key.txt)." >&2
  exit 1
fi

sops --encrypt --output "$ENCRYPTED_FILE" "$SECRETS_FILE"
echo "Encrypted -> $ENCRYPTED_FILE (safe to store/commit; $SECRETS_FILE stays local and gitignored)"
