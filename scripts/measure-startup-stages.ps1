param(
    [Parameter(Mandatory=$true)] [string] $Binary,
    [ValidateRange(1,30)] [int] $Runs=5
)
$ErrorActionPreference='Stop'
$root=Join-Path $PSScriptRoot ("../target/stage-runs/" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
New-Item -ItemType Directory -Path "$root/data" | Out-Null
New-Item -ItemType File -Path "$root/portable.txt" | Out-Null
Copy-Item -LiteralPath $Binary -Destination "$root/rust-player.exe"
$old=$env:RUST_PLAYER_STARTUP_TIMING
try {
    $env:RUST_PLAYER_STARTUP_TIMING='1'
    foreach ($count in 0,100000) {
        $tracks=@(for($i=0;$i -lt $count;$i++){[IO.Path]::Combine([IO.Path]::GetFullPath($root),'missing',"track-$i.wav")})
        $json=@{media_keys=$false; audio_setup_done=$true; check_for_updates=$false; restore_last_track=$false; playlists=@(@{name='Test';tracks=$tracks;sort='Album'})} | ConvertTo-Json -Depth 6 -Compress
        for($i=0;$i -le $Runs;$i++) {
            [IO.File]::WriteAllText("$root/data/library.json",$json)
            $csv="$root/data/startup-timing.csv"
            if(Test-Path -LiteralPath $csv){Remove-Item -LiteralPath $csv}
            $p=Start-Process -FilePath "$root/rust-player.exe" -WindowStyle Normal -PassThru
            try {
                if(!$p.WaitForInputIdle(12000)){throw 'UI timeout'}
                Start-Sleep -Milliseconds 900
            } finally {
                $p.Refresh()
                if(!$p.HasExited) {
                    [void]$p.CloseMainWindow()
                    if(!$p.WaitForExit(2000)){$p.Refresh();[void]$p.CloseMainWindow()}
                    if(!$p.WaitForExit(10000)){throw "Test window failed to close in $root"}
                }
                $p.Dispose()
            }
            $row=[ordered]@{Entries=$count;Run=$i}
            foreach($mark in Import-Csv $csv){$row[$mark.stage]=[long]$mark.micros}
            if(!$row.first_ui_built){throw 'Missing UI sample'}
            [pscustomobject]$row | Export-Csv "$root/stages.csv" -Append -NoTypeInformation
        }
    }
} finally {
    $env:RUST_PLAYER_STARTUP_TIMING=$old
}
Get-Content "$root/stages.csv"
