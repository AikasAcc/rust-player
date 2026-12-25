param([Parameter(Mandatory)][string]$Asset, [Parameter(Mandatory)][string]$PrivateKey)
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $Asset
if ($file.Name -cnotmatch '^Rust-Player-v\d+\.\d+\.\d+-(Windows-x64\.exe|linux-x86_64)$') { throw 'Expected a stable Rust Player release executable.' }
$key = (Get-Item -LiteralPath $PrivateKey).FullName
$root = (Get-Item "$PSScriptRoot\..").FullName
if ($key.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase)) { throw 'Keep the private key outside this repository.' }
$public = "$root\src\update\public.pem"
$hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
$message = [IO.Path]::GetTempFileName()
$sig = [IO.Path]::GetTempFileName()
try {
    [IO.File]::WriteAllText($message, "rust-player-update-v1`n$($file.Name)`n$hash`n", [Text.Encoding]::ASCII)
    & openssl pkeyutl -sign -inkey $key -rawin -in $message -out $sig
    if ($LASTEXITCODE -ne 0) { throw 'Signing failed.' }
    & openssl pkeyutl -verify -pubin -inkey $public -rawin -in $message -sigfile $sig
    if ($LASTEXITCODE -ne 0) { throw 'Signature does not match the pinned public key.' }
    [IO.File]::Copy($sig, "$($file.FullName).sig", $true)
} finally {
    Remove-Item -LiteralPath $message,$sig
}
