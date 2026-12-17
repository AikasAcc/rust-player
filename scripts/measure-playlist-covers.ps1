# A disposable empty Windows profile. Only instances launched here are closed.
param(
    [Parameter(Mandatory=$true)] [ValidatePattern('^rc[0-9]+$')] [string] $Version,
    [ValidateRange(1,30)] [int] $Runs=3
)
$ErrorActionPreference = 'Stop'
$root = Join-Path (Split-Path -Parent $PSScriptRoot) ("target/roadmap011/isolate-$Version-" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
$exe = Join-Path $root 'rust-player.exe'
New-Item -ItemType Directory -Path "$root/data" | Out-Null
New-Item -ItemType File -Path "$root/portable.txt" | Out-Null
Copy-Item -LiteralPath (Join-Path $PSScriptRoot "../target/release-package/v0.11.0-$Version/stage/rust-player.exe") -Destination $exe
for ($i=1; $i -le $Runs; $i++) {
    foreach ($mode in 'both','header','sidebar','neither') {
        $profile = @{
            audio_setup_done=$true
            media_keys=$false
            check_for_updates=$false
            restore_last_track=$false
            playlists=@(@{name='Test';tracks=@();sort='Album'})
            playlist_art=@{
                header=($mode -in 'both','header')
                size=if($mode -in 'both','sidebar'){30}else{0}
            }
        }
        [IO.File]::WriteAllText("$root/data/library.json", ($profile | ConvertTo-Json -Depth 6))
        $p = Start-Process -FilePath $exe -WindowStyle Normal -PassThru
        try {
            if (!$p.WaitForInputIdle(10000)) { throw 'UI timeout' }
            Start-Sleep -Milliseconds 1200
            $p.Refresh()
            if (!$p.MainWindowHandle) { throw 'Missing test window' }
            [pscustomobject]@{
                Version=$Version
                Mode=$mode
                Run=$i
                PrivateMiB=[math]::Round($p.PrivateMemorySize64/1MB,2)
                WorkingMiB=[math]::Round($p.WorkingSet64/1MB,2)
                Threads=$p.Threads.Count
            } | Export-Csv "$root/memory.csv" -Append -NoTypeInformation
        } finally {
            if (!$p.HasExited) {
                [void]$p.CloseMainWindow()
                if (!$p.WaitForExit(6000)) {throw 'Test window exit timeout'}
            }
            $p.Dispose()
        }
    }
}
Write-Output $root
