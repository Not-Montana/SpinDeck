param(
    [ValidateSet("auto", "dark", "light")]
    [string]$IconMode = "auto"
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\SpinDeck"
$ExePath = Join-Path $InstallDir "spindeck.exe"

Write-Host "==> Installing SpinDeck to $InstallDir ..."
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Force (Join-Path $ScriptDir "spindeck.exe") $ExePath

# Copy bundled companion tools (ffmpeg/ffprobe), DLLs, and GTK4 runtime folders if present
Get-ChildItem -Path $ScriptDir -Filter "*.exe" -ErrorAction SilentlyContinue | Where-Object { $_.Name -ne "spindeck.exe" } | ForEach-Object {
    Copy-Item -Force $_.FullName (Join-Path $InstallDir $_.Name)
}
Get-ChildItem -Path $ScriptDir -Filter "*.dll" -ErrorAction SilentlyContinue | ForEach-Object {
    Copy-Item -Force $_.FullName (Join-Path $InstallDir $_.Name)
}
foreach ($dir in @("share", "lib")) {
    $srcDir = Join-Path $ScriptDir $dir
    if (Test-Path $srcDir) {
        Copy-Item -Recurse -Force $srcDir (Join-Path $InstallDir $dir)
    }
}

# Detect Windows dark/light theme for the icon
if ($IconMode -eq "auto") {
    try {
        $reg = Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize" -Name "AppsUseLightTheme" -ErrorAction Stop
        if ($reg.AppsUseLightTheme -eq 0) {
            $IconMode = "dark"
        } else {
            $IconMode = "light"
        }
    } catch {
        $IconMode = "dark"
    }
}

$IconSrcName = if ($IconMode -eq "light") { "spindeck-lightmode.ico" } else { "spindeck-darkmode.ico" }
$IconSrc = Join-Path $ScriptDir $IconSrcName
$IconDest = Join-Path $InstallDir "spindeck.ico"
if (Test-Path $IconSrc) {
    Copy-Item -Force $IconSrc $IconDest
}

# Create Start Menu shortcut
$StartMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$ShortcutPath = Join-Path $StartMenu "SpinDeck.lnk"
$WshShell = New-Object -ComObject WScript.Shell
$Shortcut = $WshShell.CreateShortcut($ShortcutPath)
$Shortcut.TargetPath = $ExePath
$Shortcut.WorkingDirectory = $InstallDir
if (Test-Path $IconDest) {
    $Shortcut.IconLocation = "$IconDest,0"
}
$Shortcut.Description = "10-foot TV optical disc and media player"
$Shortcut.Save()

Write-Host "==> SpinDeck installed!"
Write-Host "    Icon variant: $IconMode ($IconSrcName)"
Write-Host "    Launch from the Start Menu or run: $ExePath"
