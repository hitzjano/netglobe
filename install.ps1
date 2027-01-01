<#
Installs or updates netglobe for the current user. No administrator rights needed.

  irm https://raw.githubusercontent.com/hitzjano/netglobe/main/install.ps1 | iex

Uninstall (add -Purge to also delete settings and the location database):

  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/hitzjano/netglobe/main/install.ps1))) -Uninstall
#>
param(
    [switch]$Uninstall,
    [switch]$Purge,
    [string]$Source = 'https://github.com/hitzjano/netglobe/releases/latest/download'
)

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $folder = Join-Path $env:LOCALAPPDATA 'Programs\netglobe'
    $exe = Join-Path $folder 'netglobe.exe'
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'netglobe.lnk'

    # Reads and writes PATH unexpanded, so that entries like %USERPROFILE%\bin stay as they are.
    function Set-UserPath([scriptblock]$Change) {
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
        try {
            $old = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
            $entries = @($old -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $folder })
            $new = (@(& $Change $entries) -join ';')
            if ($new -eq $old) { return }
            $key.SetValue('Path', $new, 'ExpandString')
        } finally { $key.Close() }
        # Setting any variable this way tells running programs that the environment changed.
        [Environment]::SetEnvironmentVariable('netglobe_refresh', $null, 'User')
    }

    function Stop-Netglobe {
        $running = Get-Process netglobe -ErrorAction SilentlyContinue | Where-Object Path -eq $exe
        if (-not $running) { return $false }
        $running | Stop-Process -Force
        $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
        return $true
    }

    # Windows can keep a program file locked for a moment after the program has ended.
    function Invoke-Patiently([scriptblock]$Action) {
        foreach ($try in 1..20) {
            try { & $Action; return } catch { if ($try -eq 20) { throw } }
            Start-Sleep -Milliseconds 250
        }
    }

    if ($Uninstall) {
        $null = Stop-Netglobe
        Invoke-Patiently { if (Test-Path $folder) { Remove-Item $folder -Recurse -Force } }
        if (Test-Path $shortcut) { Remove-Item $shortcut -Force }
        Set-UserPath { param($entries) $entries }
        if ($Purge) {
            $data = Join-Path $env:LOCALAPPDATA 'netglobe'
            if (Test-Path $data) { Remove-Item $data -Recurse -Force }
            Write-Host 'netglobe, its settings and the location database are removed.'
        } else {
            Write-Host 'netglobe is removed. Settings and the location database are kept, -Purge deletes them too.'
        }
        return
    }

    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($arch -notin 'AMD64', 'ARM64') { throw "There is no ready-made program for $arch, only for x86_64 (AMD64)." }
    if ($arch -eq 'ARM64') {
        if ([Environment]::OSVersion.Version.Build -lt 22000) {
            throw 'There is no ready-made program for ARM64, and only Windows 11 can run the x86_64 version.'
        }
        Write-Warning 'This is the x86_64 version. Windows 11 on ARM runs it through emulation.'
    }
    # Windows PowerShell 5.1 may still start with older protocols.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $name = 'netglobe-windows-x86_64.zip'
    $work = Join-Path ([IO.Path]::GetTempPath()) "netglobe-install-$([guid]::NewGuid())"
    $download = Join-Path $work $name
    try {
        Write-Host 'Downloading netglobe ...'
        New-Item $work -ItemType Directory | Out-Null
        Invoke-WebRequest "$Source/$name" -OutFile $download -UseBasicParsing
        $sums = (Invoke-WebRequest "$Source/$name.sha256" -UseBasicParsing).Content
        if ($sums -is [byte[]]) { $sums = [Text.Encoding]::ASCII.GetString($sums) }
        $hash = (Get-FileHash $download -Algorithm SHA256).Hash
        if ($hash -ne ($sums.Trim() -split '\s+')[0]) { throw 'The checksum does not match. Nothing was installed.' }
        Expand-Archive $download $work

        $restart = Stop-Netglobe
        New-Item $folder -ItemType Directory -Force | Out-Null
        # Renaming works even while the old file is still locked, overwriting does not.
        $old = Join-Path $folder "$([guid]::NewGuid()).old"
        Invoke-Patiently { if (Test-Path $exe) { Move-Item $exe $old } }
        try { Invoke-Patiently { Move-Item (Join-Path $work 'netglobe.exe') $exe } } catch {
            if (Test-Path $old) { Move-Item $old $exe }
            throw
        }
        # What is still locked now goes with the next update.
        Remove-Item (Join-Path $folder '*.old') -Force -ErrorAction SilentlyContinue
    } finally {
        if (Test-Path $work) { Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue }
    }

    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    $link.TargetPath = $exe
    $link.Description = 'See which program talks to which server'
    $link.Save()

    Set-UserPath { param($entries) $entries + $folder }
    if (($env:Path -split ';') -notcontains $folder) { $env:Path += ";$folder" }

    $version = (Get-Item $exe).VersionInfo.ProductVersion
    Write-Host "Installed netglobe $version in $folder"
    if ($restart) { Start-Process $exe }
    Write-Host 'Start it from the Start menu or with: netglobe'
}
