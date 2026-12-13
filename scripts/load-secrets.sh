#!/usr/bin/env bash
# Load SOPS-encrypted secrets into THIS shell's environment.
# Source it (do not execute) so the vars persist:
#   source scripts/load-secrets.sh [secrets.enc.env]
# Values are never printed; only the loaded variable names are shown.
# If your age key is passphrase-protected, age prompts once during decrypt.

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  echo "Note: run with 'source scripts/load-secrets.sh' so variables persist in your shell." >&2
fi

command -v sops >/dev/null 2>&1 || {
  echo "sops not found. Install: apt install sops age  (or see https://getsops.io)" >&2
  return 1 2>/dev/null || exit 1
}

SECRETS_FILE="${1:-secrets.enc.env}"
[ -f "$SECRETS_FILE" ] || {
  echo "Encrypted file '$SECRETS_FILE' not found. Run ./scripts/encrypt-secrets.sh first (see README 'Secrets (SOPS)')." >&2
  return 1 2>/dev/null || exit 1
}

# Default age key locations (override by exporting SOPS_AGE_KEY_FILE).
if [ -z "${SOPS_AGE_KEY_FILE:-}" ]; then
  if [ -f "erza-age-key.txt" ]; then
    export SOPS_AGE_KEY_FILE="erza-age-key.txt"
  elif [ -f "$HOME/.config/sops/age/keys.txt" ]; then
    export SOPS_AGE_KEY_FILE="$HOME/.config/sops/age/keys.txt"
  fi
fi

loaded=""
while IFS='=' read -r key value || [ -n "${key:-}" ]; do
  case "$key" in
    ''|'#'*) continue ;;
  esac
  # Tolerate CRLF files (Windows-edited secrets.env): strip trailing CR.
  value="${value%$'\r'}"
  # Strip one pair of surrounding quotes, if present.
  case "$value" in
    \"*\") value="${value#\"}"; value="${value%\"}" ;;
    \'*\') value="${value#\'}"; value="${value%\'}" ;;
  esac
  export "$key=$value"
  loaded="$loaded $key"
done < <(sops -d --output-type dotenv "$SECRETS_FILE")

echo "Loaded into this session:$loaded (values not shown)"
echo "Tip: run  ./target/release/erza doctor  to confirm (shows present=true/false only)"
