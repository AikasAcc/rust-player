# Windows-only. Repeatedly opens fresh portable test instances. No music is played.
param(
    [Parameter(Mandatory=$true)] [string] $Reference,
    [Parameter(Mandatory=$true)] [string] $Candidate,
    [ValidateRange(1,100)] [int] $Runs = 10,
    [switch] $RequirePlayerTitle
)
$ErrorActionPreference='Stop'
$root = Join-Path (Split-Path -Parent $PSScriptRoot) ("target/startup-runs/" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
New-Item -ItemType Directory -Path $root | Out-Null
$builds=@{reference=$Reference;candidate=$Candidate}
$builds.GetEnumerator() | ForEach-Object {
    [pscustomobject]@{Build=$_.Key;SHA256=(Get-FileHash -LiteralPath $_.Value).Hash}
} | Export-Csv (Join-Path $root 'builds.csv')
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class PlayerWindowProbe {
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr w);
[DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr w,uint msg,IntPtr wp,IntPtr lp,uint flags,uint timeout,out IntPtr value);
}
"@
foreach ($size in 0,100000) {
    $tracks = @(for($i=0;$i -lt $size;$i++){[IO.Path]::Combine($root,'missing',"track-$i.wav")})
    $json = @{media_keys=$false; audio_setup_done=$true;check_for_updates=$false;restore_last_track=$false;playlists=@(@{name='Test';tracks=$tracks;sort='Album'})} | ConvertTo-Json -Depth 6 -Compress
    foreach($name in $builds.Keys){
        $folder=Join-Path $root "$name-$size"
        New-Item -ItemType Directory -Path (Join-Path $folder data) | Out-Null
        New-Item -ItemType File -Path (Join-Path $folder portable.txt) | Out-Null
        Copy-Item -LiteralPath $builds[$name] -Destination (Join-Path $folder rust-player.exe)
    }
    for($i=0;$i -le $Runs;$i++) {
        $order=if($i%2){'reference','candidate'}else{'candidate','reference'}
        foreach($name in $order){
            $folder=Join-Path $root "$name-$size"
            [IO.File]::WriteAllText((Join-Path $folder 'data/library.json'),$json)
            $timer=[Diagnostics.Stopwatch]::StartNew()
            $p=Start-Process -FilePath (Join-Path $folder rust-player.exe) -PassThru -WindowStyle Normal
            try {
                do {
                    Start-Sleep -Milliseconds 5
                    $p.Refresh()
                    $w=$p.MainWindowHandle
                    # A graphics driver can expose a temporary window before the player.
                    if ($RequirePlayerTitle -and $p.MainWindowTitle -ne 'Rust Player') { $w=[IntPtr]::Zero }
                } until (($w -and [PlayerWindowProbe]::IsWindowVisible($w)) -or $timer.ElapsedMilliseconds -gt 20000 -or $p.HasExited)
                if(!$w -or $p.HasExited){throw "Missing test window for $name"}
                $visible=$timer.ElapsedMilliseconds
                $result=[IntPtr]::Zero
                $reply=[PlayerWindowProbe]::SendMessageTimeout($w,0,0,0,2,10000,[ref]$result)
                $responded=if ($reply -ne [IntPtr]::Zero){$timer.ElapsedMilliseconds}else{-1}
                Start-Sleep -Milliseconds 1000
                $p.Refresh()
                [pscustomobject]@{Build=$name;Entries=$size;Run=$i;VisibleMs=$visible;ReplyMs=$responded;WorkingBytes=$p.WorkingSet64;PrivateBytes=$p.PrivateMemorySize64} | Export-Csv (Join-Path $root startup.csv) -Append
            } finally {
                if(!$p.HasExited){
                    [void]$p.CloseMainWindow()
                    if(!$p.WaitForExit(2000)){$p.Refresh();[void]$p.CloseMainWindow()}
                    if(!$p.WaitForExit(10000)){throw "Test window did not close in $folder"}
                }
            }
        }
    }
}
Write-Output $root
