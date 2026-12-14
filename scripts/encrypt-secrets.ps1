# Encrypt secrets.env -> secrets.enc.env with SOPS (age recipient from .sops.yaml).
# Usage: .\scripts\encrypt-secrets.ps1 [-SecretsFile secrets.env] [-EncryptedFile secrets.enc.env]
param(
    [string]$SecretsFile = "secrets.env",
    [string]$EncryptedFile = "secrets.enc.env"
)
$ErrorActionPreference = "Stop"

if (-not (Get-Command sops -ErrorAction SilentlyContinue)) {
    throw "sops not found. Install: winget install SecretsOPerationS.SOPS FiloSottile.age"
}
if (-not (Test-Path $SecretsFile)) {
    throw "Plaintext '$SecretsFile' not found. Copy secrets.env.example to secrets.env and fill it in locally."
}
$sopsYaml = Join-Path (Split-Path $PSScriptRoot -Parent) ".sops.yaml"
if ((Test-Path $sopsYaml) -and (Select-String -Path $sopsYaml -Pattern "age:\s*REPLACE_WITH_AGE_PUBLIC_KEY" -Quiet)) {
    throw "Replace REPLACE_WITH_AGE_PUBLIC_KEY in .sops.yaml with your age1q... public key (age-keygen -p -o erza-age-key.txt)."
}

sops --encrypt --output $EncryptedFile $SecretsFile
if ($LASTEXITCODE -ne 0) { throw "sops encrypt failed (exit $LASTEXITCODE)" }
Write-Host "Encrypted -> $EncryptedFile (safe to store/commit; $SecretsFile stays local and gitignored)"
