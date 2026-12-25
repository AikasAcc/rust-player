param([Parameter(Mandatory)][string]$Asset, [string]$PrivateKey)
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $Asset
if ($file.Name -cnotmatch '^Rust-Player-v\d+\.\d+\.\d+-(Windows-x64\.exe|linux-x86_64)$') { throw 'Expected a stable Rust Player release executable.' }
$useVault = !$PrivateKey
if ($useVault) {
    if (!$IsWindows -or $PSVersionTable.PSVersion.Major -lt 7) { throw 'Local signing requires PowerShell 7 on Windows.' }
    $PrivateKey = Join-Path $env:LOCALAPPDATA 'RustPlayerSigning\release-ed25519.dpapi'
    $openssl = Join-Path $env:ProgramFiles 'Git\usr\bin\openssl.exe'
} else {
    $openssl = (Get-Command openssl -CommandType Application).Source
}
$key = (Get-Item -LiteralPath $PrivateKey).FullName
$root = (Get-Item "$PSScriptRoot\..").FullName
if ($key.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase)) { throw 'Keep the private key outside this repository.' }
$public = "$root\src\update\public.pem"
$hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
$message = [IO.Path]::GetTempFileName()
$sig = [IO.Path]::GetTempFileName()
try {
    [IO.File]::WriteAllText($message, "rust-player-update-v1`n$($file.Name)`n$hash`n", [Text.Encoding]::ASCII)
    if ($useVault) {
        $build = cargo build --locked --manifest-path "$root\Cargo.toml" --example sign_release --message-format=json
        if ($LASTEXITCODE -ne 0) { throw 'Cannot build the local signing tool.' }
        $exe = $build | ConvertFrom-Json | Where-Object { $_.target.name -eq 'sign_release' -and $_.executable }
        if (!$exe.executable) { throw 'Cannot locate the signing tool.' }
        $p = [Diagnostics.Process]::new()
        $p.StartInfo.FileName = $exe.executable
        $p.StartInfo.UseShellExecute = $false
        $p.StartInfo.CreateNoWindow = $true
        $p.StartInfo.RedirectStandardInput = $true
        $p.StartInfo.ArgumentList.Add($message)
        $p.StartInfo.ArgumentList.Add($sig)
        try {
            [void]$p.Start()
            try {
                $der = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($key), $null, 'CurrentUser')
                try {
                    $p.StandardInput.BaseStream.Write($der, 0, $der.Length)
                } finally {
                    [Array]::Clear($der, 0, $der.Length)
                }
            } finally {
                $p.StandardInput.Close()
            }
            $p.WaitForExit()
            if ($p.ExitCode -ne 0) { throw 'Signing failed.' }
        } finally {
            $p.Dispose()
        }
    } else {
        & $openssl pkeyutl -sign -inkey $key -rawin -in $message -out $sig
        if ($LASTEXITCODE -ne 0) { throw 'Signing failed.' }
    }
    & $openssl pkeyutl -verify -pubin -inkey $public -rawin -in $message -sigfile $sig
    if ($LASTEXITCODE -ne 0) { throw 'Signature does not match the pinned public key.' }
    [IO.File]::Copy($sig, "$($file.FullName).sig", $true)
} finally {
    Remove-Item -LiteralPath $message,$sig
}
