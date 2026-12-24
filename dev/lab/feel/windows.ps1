# One run of a game on Windows with PresentMon beside it, for feel.py. Start it over ssh from an
# administrator's shell; the game itself runs in the desktop session of whoever is logged in there.
#   windows.ps1 -Name win-1 -Exe D:\...\Cyberpunk2077.exe -Arguments "-benchmark -skipStartScreen" `
#               -Settings cyberpunk.json -Until <folder of benchmark results>
#   windows.ps1 -Name fortnite -Listen FortniteClient-Win64-Shipping.exe
# With -Listen it starts nothing: it records that program whenever it presents, until Ctrl+C. PresentMon only
# reads Windows' own event trace, so nothing is loaded into the game or reads its memory.
# Results land in %USERPROFILE%\dwerg-feel-runs\<Name>; copy the folder and run `feel.py report` on it.
param([Parameter(Mandatory)][string]$Name, [string]$Exe, [string]$Arguments = "", [string]$Listen,
      [string]$Settings, [string]$SettingsPath = "$env:LOCALAPPDATA\CD Projekt Red\Cyberpunk 2077\UserSettings.json",
      [string]$Until, [int]$Limit = 300, [string]$User = $env:USERNAME)
$ErrorActionPreference = "Stop"
$root = "$env:USERPROFILE\dwerg-feel-runs"; $out = "$root\$Name"
New-Item -ItemType Directory -Force $out | Out-Null
$version = "2.6.0"; $hash = "B2A706BC6AD475749E3B7E3409263AA1E6906D45BDCF993F6DBC0F660188F1AF"
$pm = "$root\PresentMon-$version.exe"
if (-not (Test-Path $pm)) {
    Invoke-WebRequest -UseBasicParsing "https://github.com/GameTechDev/PresentMon/releases/download/v$version/PresentMon-$version-x64.exe" -OutFile $pm
}
if ((Get-FileHash $pm).Hash -ne $hash) { throw "PresentMon does not match its hash" }

$process = if ($Listen) { $Listen } else { Split-Path $Exe -Leaf }
$session = "dwerg-feel-$Name"
$watch = @("--process_name", $process, "--output_file", "$out\presentmon.csv", "--v1_metrics", "--date_time", "--no_console_stats",
           "--no_track_input", "--stop_existing_session", "--session_name", $session)
if ($Listen) { & $pm @watch; return }

$kept = $null
if ($Settings) {
    if (Test-Path $SettingsPath) { $kept = "$out\settings-before.json"; Copy-Item $SettingsPath $kept -Force }
    New-Item -ItemType Directory -Force (Split-Path $SettingsPath) | Out-Null
    Copy-Item $Settings $SettingsPath -Force
}
$gpu = Start-Process nvidia-smi -NoNewWindow -PassThru -RedirectStandardOutput "$out\gpu.csv" -ArgumentList "--format=csv,noheader,nounits -lms 1000 --query-gpu=timestamp,utilization.gpu,power.draw,clocks.gr,temperature.gpu,memory.used"
# Package power, clock against the base clock and why Windows says the clock is held back, once a second.
$counters = '"\Energy Meter(*)\Power" "\Processor Information(_Total)\% Processor Performance" "\Processor Information(_Total)\Performance Limit Flags" "\Processor Information(_Total)\% Processor Utility" "\Thermal Zone Information(*)\Temperature"'
$cpu = Start-Process typeperf -NoNewWindow -PassThru -RedirectStandardOutput "$out\typeperf.log" -ArgumentList "$counters -si 1 -f CSV -y -o `"$out\cpu-windows.csv`""
$record = Start-Process $pm -NoNewWindow -PassThru -ArgumentList ($watch | ForEach-Object { "`"$_`"" })
try {
    $began = Get-Date
    $action = New-ScheduledTaskAction -Execute $Exe -Argument $Arguments -WorkingDirectory (Split-Path $Exe)
    $who = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive
    Register-ScheduledTask -TaskName "dwerg-feel" -Action $action -Principal $who -Force | Out-Null
    Start-ScheduledTask -TaskName "dwerg-feel"
    while (((Get-Date) - $began).TotalSeconds -lt $Limit) {
        Start-Sleep 1
        if ($Until -and (Test-Path $Until)) {
            $done = Get-ChildItem $Until -Recurse -Filter summary.json | Where-Object LastWriteTime -gt $began | Select-Object -First 1
            if ($done) {
                Start-Sleep 1
                Copy-Item $done.FullName "$out\summary.json"
                $own = Join-Path $done.DirectoryName "frames.csv"; if (Test-Path $own) { Copy-Item $own "$out\frames.csv" }
                $s = Get-Content $done.FullName -Raw | ConvertFrom-Json
                # PresentMon and nvidia-smi write local time, and feel.py reads both as such.
                $end = [DateTimeOffset]::new($done.LastWriteTime).ToUnixTimeMilliseconds() / 1000
                [IO.File]::WriteAllText("$out\window.json", (@{from = $end - $s.Data.time; to = $end} | ConvertTo-Json))
                break
            }
        }
        if (((Get-Date) - $began).TotalSeconds -gt 30 -and -not (Get-Process ([IO.Path]::GetFileNameWithoutExtension($Exe)) -ErrorAction SilentlyContinue)) { "the game ended by itself"; break }
    }
} finally {
    # A game that is still ending writes its settings again, so nothing is put back before it is gone.
    Get-Process ([IO.Path]::GetFileNameWithoutExtension($Exe)) -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process $_ -Force; $_.WaitForExit(20000) | Out-Null }
    Unregister-ScheduledTask -TaskName "dwerg-feel" -Confirm:$false -ErrorAction SilentlyContinue
    & $pm --terminate_existing_session --session_name $session 2>$null | Out-Null
    $record.WaitForExit(20000) | Out-Null  # it still writes what it has buffered
    $record, $gpu, $cpu | Where-Object { -not $_.HasExited } | Stop-Process -Force
    if ($kept) { Copy-Item $kept $SettingsPath -Force } elseif ($Settings) { Remove-Item $SettingsPath }
    if ($kept -and (Get-FileHash $kept).Hash -ne (Get-FileHash $SettingsPath).Hash) { "THE SETTINGS WERE NOT PUT BACK, they are in $kept" }
}
Get-ChildItem $out | Select-Object Name, Length
