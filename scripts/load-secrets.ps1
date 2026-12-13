# Load SOPS-encrypted secrets into THIS PowerShell session's environment.
# Dot-source it so the vars persist for commands you run afterwards:
#   . .\scripts\load-secrets.ps1            # optional: -SecretsFile X.enc -AgeKeyFile Y.txt
# Values are never printed; only the loaded variable names are shown.
# If your age key is passphrase-protected, age prompts once during decrypt.
param(
    [string]$SecretsFile = "secrets.enc.env",
    [string]$AgeKeyFile = ""
)
$ErrorActionPreference = "Stop"

if (-not (Get-Command sops -ErrorAction SilentlyContinue)) {
    throw "sops not found. Install: winget install SecretsOPerationS.SOPS FiloSottile.age"
}
if (-not (Test-Path $SecretsFile)) {
    throw "Encrypted file '$SecretsFile' not found. Run .\scripts\encrypt-secrets.ps1 first (see README 'Secrets (SOPS)')."
}

if (-not $AgeKeyFile) { $AgeKeyFile = $env:SOPS_AGE_KEY_FILE }
if (-not $AgeKeyFile) {
    foreach ($candidate in @("erza-age-key.txt", (Join-Path $HOME ".config\sops\age\keys.txt"))) {
        if (Test-Path $candidate) { $AgeKeyFile = $candidate; break }
    }
}
if ($AgeKeyFile) { $env:SOPS_AGE_KEY_FILE = $AgeKeyFile }

$lines = & sops -d --output-type dotenv $SecretsFile
if ($LASTEXITCODE -ne 0) { throw "sops decrypt failed (exit $LASTEXITCODE)" }

$loaded = @()
foreach ($line in $lines) {
    $line = $line.Trim()
    if (-not $line -or $line.StartsWith("#")) { continue }
    $eq = $line.IndexOf("=")
    if ($eq -lt 1) { continue }
    $name = $line.Substring(0, $eq).Trim()
    $value = $line.Substring($eq + 1).Trim()
    if (($value.StartsWith('"') -and $value.EndsWith('"')) -or
        ($value.StartsWith("'") -and $value.EndsWith("'"))) {
        $value = $value.Substring(1, $value.Length - 2)
    }
    Set-Item -Path "Env:$name" -Value $value
    $loaded += $name
}
Write-Host "Loaded into this session: $($loaded -join ', ') (values not shown)"
Write-Host "Tip: run  .\target\release\erza.exe doctor  to confirm (shows present=true/false only)"
