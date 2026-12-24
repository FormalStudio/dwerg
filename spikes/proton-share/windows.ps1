# The scene on Windows itself, as an administrator over ssh; it runs in the session on the screen. The counterpart
# of linux.sh: a cold round, whose pipeline cache is empty, then warm ones.   windows.ps1 <rounds> [seconds]
# Expects godot.exe and proj beside this file. Results in out\results.txt.
param([int]$Rounds = 2, [int]$Seconds = 20, [string]$User = $env:USERNAME)
$here = $PSScriptRoot; $out = "$here\out"
Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $out | Out-Null
Remove-Item "$env:APPDATA\Godot\app_userdata\proton-share" -Recurse -Force -ErrorAction SilentlyContinue
$who = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive
foreach ($n in @("cold") + 1..$Rounds) { foreach ($load in "cpu", "gpu") { foreach ($driver in ("vulkan", "d3d12" | Sort-Object { Get-Random })) {
    $to = "$out\windows-$driver-$load-$n"; New-Item -ItemType Directory -Force $to | Out-Null
    $words = "--path `"$here\proj`" --rendering-driver $driver --log-file `"$to\log.txt`" -- $load $Seconds `"$to`""
    Register-ScheduledTask dwerg-scene -Action (New-ScheduledTaskAction -Execute "$here\godot.exe" -Argument $words) -Principal $who -Force | Out-Null
    Start-ScheduledTask dwerg-scene; Start-Sleep 14
    $gpu = nvidia-smi --query-gpu=utilization.gpu,power.draw,clocks.gr --format=csv,noheader
    for ($i = 0; $i -lt 35 -and -not (Test-Path "$to\frames.csv"); $i++) { Start-Sleep 1 }
    Start-Sleep 2; Get-Process godot -ErrorAction SilentlyContinue | Stop-Process -Force
    if (-not (Test-Path "$to\frames.csv")) { "$driver $load ${n}: no result"; continue }
    $rows = Import-Csv "$to\frames.csv"; $ms = $rows | ForEach-Object { [double]$_.ms } | Sort-Object; $c = $ms.Count
    $new = for ($i = 0; $i -lt $c - 1; $i++) { if ($rows[$i].new_shaders -eq "1") { [math]::Max([double]$rows[$i].ms, [double]$rows[$i + 1].ms) } }
    $line = "{0:HH:mm:ss} windows {1} {2} {3}: {4} frames, {5:n1} fps, median {6:n2} 99% {7:n2} 99.9% {8:n2} worst {9:n2} new shaders {10} gpu {11}" -f (Get-Date), $load, $driver, $n, $c,
        ($c * 1000 / ($ms | Measure-Object -Sum).Sum), $ms[[int]($c * .5)], $ms[[int]($c * .99)], $ms[[int]($c * .999)], $ms[-1], ($new -join " "), $gpu
    $line; Add-Content "$out\results.txt" $line
} } }
Unregister-ScheduledTask dwerg-scene -Confirm:$false
