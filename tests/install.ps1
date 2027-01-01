# Tests install.ps1 with a local "release". Usage: tests/install.ps1 -Exe <netglobe.exe>
# Installs for the current user and removes everything again, so do not run it where netglobe is in use.
param([Parameter(Mandatory)][string]$Exe, [string]$Python = 'python')
$ErrorActionPreference = 'Stop'
$release = Join-Path ([IO.Path]::GetTempPath()) "netglobe-release-$PID"
New-Item $release -ItemType Directory | Out-Null
$name = 'netglobe-windows-x86_64.zip'
Copy-Item $Exe "$release\netglobe.exe"
Compress-Archive "$release\netglobe.exe" "$release\$name"
$good = "$((Get-FileHash "$release\$name").Hash.ToLower())  $name"
$installer = [scriptblock]::Create((Get-Content "$PSScriptRoot\..\install.ps1" -Raw))
$url = 'http://127.0.0.1:8123'
$target = "$env:LOCALAPPDATA\Programs\netglobe\netglobe.exe"
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'netglobe.lnk'
function Get-RawPath { (Get-Item HKCU:\Environment).GetValue('Path', '', 'DoNotExpandEnvironmentNames') }
function Assert($condition, $text) { if (-not $condition) { throw "failed: $text" }; "ok: $text" }

$server = Start-Process $Python "-m http.server 8123 --bind 127.0.0.1 --directory `"$release`"" -PassThru -WindowStyle Hidden
try {
    foreach ($try in 1..60) { try { $null = Invoke-WebRequest $url -UseBasicParsing; break } catch { Start-Sleep 1 } }
    $before = Get-RawPath

    "0000  $name" | Set-Content "$release\$name.sha256" -Encoding ascii
    $message = try { & $installer -Source $url; '' } catch { "$_" }
    Assert ($message -like '*checksum does not match*') 'wrong checksum is refused'
    Assert (-not (Test-Path $target)) 'nothing installed after a wrong checksum'

    $good | Set-Content "$release\$name.sha256" -Encoding ascii
    & $installer -Source $url
    Assert (Test-Path $target) 'program installed'
    Assert ((New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath -eq $target) 'Start menu entry'
    Assert ((Get-RawPath) -like '*Programs\netglobe') 'PATH extended'

    $running = Start-Process $target '--demo' -PassThru
    Start-Sleep 3
    Assert (-not $running.HasExited) 'the window opens and stays open'
    & $installer -Source $url
    Start-Sleep 2
    Assert (@(Get-Process netglobe).Count -eq 1) 'updated while running and started again'
    Assert (@((Get-RawPath) -split ';' -like '*Programs\netglobe').Count -eq 1) 'PATH entry only once'

    & $installer -Uninstall
    Assert (-not (Get-Process netglobe -ErrorAction SilentlyContinue)) 'stopped'
    Assert (-not (Test-Path (Split-Path $target)) -and -not (Test-Path $shortcut)) 'files removed'
    Assert ((Get-RawPath).TrimEnd(';') -eq $before.TrimEnd(';')) 'PATH as before'
} finally {
    Stop-Process $server.Id
    Remove-Item $release -Recurse -Force
}
