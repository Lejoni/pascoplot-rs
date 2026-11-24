<#
.SYNOPSIS
    Build and install PascoPlot (`pascoplot-rs`) on Windows 10/11.

.DESCRIPTION
    Builds the release `pascoplot.exe`, generates `pascoplot.ico`, installs into a per-user
    directory (`%LOCALAPPDATA%\Programs\PascoPlot` by default — no Administrator privileges needed),
    adds it to the User PATH, creates a Start Menu shortcut, and registers `.pascoplot` files.

.PARAMETER InstallDir
    Installation folder (default: $env:LOCALAPPDATA\Programs\PascoPlot).

.PARAMETER NoBuild
    Skip `cargo build --release` and install the existing target\release\pascoplot.exe.

.PARAMETER NoPath
    Do not modify the User PATH environment variable.

.PARAMETER NoShortcut
    Do not create a Start Menu shortcut.

.PARAMETER DesktopShortcut
    Also create a Desktop shortcut.

.PARAMETER Uninstall
    Remove PascoPlot, its shortcuts, PATH entry, and `.pascoplot` file association.

.EXAMPLE
    .\scripts\install-windows.ps1
.EXAMPLE
    .\scripts\install-windows.ps1 -DesktopShortcut
.EXAMPLE
    .\scripts\install-windows.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\PascoPlot"),
    [switch]$NoBuild,
    [switch]$NoPath,
    [switch]$NoShortcut,
    [switch]$DesktopShortcut,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$StartMenuLink = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\PascoPlot.lnk"
$DesktopLink = Join-Path ([Environment]::GetFolderPath("Desktop")) "PascoPlot.lnk"

function Remove-FromUserPath([string]$Dir) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    if ([string]::IsNullOrWhiteSpace($current)) { return }
    $normalized = $Dir.TrimEnd('\')
    $parts = $current.Split(';') | Where-Object {
        -not [string]::IsNullOrWhiteSpace($_) -and ($_.TrimEnd('\') -ine $normalized)
    }
    [Environment]::SetEnvironmentVariable("Path", ($parts -join ';'), "User")
}

function Add-ToUserPath([string]$Dir) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $normalized = $Dir.TrimEnd('\')
    $parts = @()
    if (-not [string]::IsNullOrWhiteSpace($current)) {
        $parts = $current.Split(';') | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }
    if (-not ($parts | Where-Object { $_.TrimEnd('\') -ieq $normalized })) {
        $parts += $normalized
        [Environment]::SetEnvironmentVariable("Path", ($parts -join ';'), "User")
    }
}

function Write-PngAsIco([string]$PngPath, [string]$IcoPath) {
    # Windows Vista/10/11 natively supports PNG-compressed images inside an .ico container.
    $png = [System.IO.File]::ReadAllBytes($PngPath)
    $ms = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter($ms)
    # ICONDIR (6 bytes)
    $bw.Write([uint16]0)          # Reserved
    $bw.Write([uint16]1)          # Type = ICO
    $bw.Write([uint16]1)          # Image count = 1
    # ICONDIRENTRY (16 bytes)
    $bw.Write([byte]0)            # Width = 256 (0 means 256)
    $bw.Write([byte]0)            # Height = 256
    $bw.Write([byte]0)            # Color palette
    $bw.Write([byte]0)            # Reserved
    $bw.Write([uint16]1)          # Color planes
    $bw.Write([uint16]32)         # Bits per pixel
    $bw.Write([uint32]$png.Length)# Byte size of PNG payload
    $bw.Write([uint32]22)         # Offset to PNG payload (6 + 16)
    $bw.Write($png)
    $bw.Flush()
    [System.IO.File]::WriteAllBytes($IcoPath, $ms.ToArray())
    $bw.Dispose()
    $ms.Dispose()
}

function New-Shortcut([string]$LinkPath, [string]$TargetPath, [string]$IconPath) {
    $shell = New-Object -ComObject WScript.Shell
    $sc = $shell.CreateShortcut($LinkPath)
    $sc.TargetPath = $TargetPath
    $sc.WorkingDirectory = Split-Path $TargetPath
    $sc.Description = "PASCO Wireless Sensor Plotter"
    if (Test-Path $IconPath) {
        $sc.IconLocation = "$IconPath,0"
    }
    $sc.Save()
}

if ($Uninstall) {
    Write-Host "Removing PascoPlot from $InstallDir..."
    if (Test-Path $StartMenuLink) { Remove-Item -Force $StartMenuLink }
    if (Test-Path $DesktopLink) { Remove-Item -Force $DesktopLink }
    if (Test-Path $InstallDir) { Remove-Item -Recurse -Force $InstallDir }
    Remove-FromUserPath $InstallDir

    Remove-Item -Path "HKCU:\Software\Classes\.pascoplot" -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -Path "HKCU:\Software\Classes\PascoPlot.Session" -Recurse -Force -ErrorAction SilentlyContinue

    Write-Host "PascoPlot uninstalled."
    exit 0
}

if (-not $NoBuild) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-Error @"
Rust toolchain (cargo/rustc 1.85+) not found.
Install Rust via https://rustup.rs (with the Visual Studio C++ Build Tools workload) and re-run this script.
"@
        exit 1
    }

    $PascoRustDir = Join-Path (Split-Path $Root -Parent) "pascorust"
    if (-not (Test-Path $PascoRustDir)) {
        Write-Error "Sibling crate '..\pascorust' not found next to '$Root'. Place 'pascorust' beside 'pascoplot-rs' before building."
        exit 1
    }

    Write-Host "Building PascoPlot (release)..."
    Push-Location $Root
    try {
        & cargo build --release --bin pascoplot
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

$BinSrc = Join-Path $Root "target\release\pascoplot.exe"
if (-not (Test-Path $BinSrc)) {
    Write-Error "Release binary not found at '$BinSrc'."
    exit 1
}

Write-Host "Installing PascoPlot to $InstallDir..."
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

$ExeDest = Join-Path $InstallDir "pascoplot.exe"
$IcoDest = Join-Path $InstallDir "pascoplot.ico"
Copy-Item -Force $BinSrc $ExeDest
Copy-Item -Force (Join-Path $Root "LICENSE") (Join-Path $InstallDir "LICENSE")

# Generate crisp 256x256 .ico using the binary's built-in SVG rasterizer
$TmpPng = Join-Path ([System.IO.Path]::GetTempPath()) "pascoplot_icon_$PID.png"
try {
    & $ExeDest --render-icon $TmpPng --render-icon-size 256
    if ((Test-Path $TmpPng) -and $LASTEXITCODE -eq 0) {
        Write-PngAsIco $TmpPng $IcoDest
    }
} finally {
    Remove-Item -Force $TmpPng -ErrorAction SilentlyContinue
}

if (-not $NoPath) {
    Add-ToUserPath $InstallDir
}

if (-not $NoShortcut) {
    New-Shortcut $StartMenuLink $ExeDest $IcoDest
}
if ($DesktopShortcut) {
    New-Shortcut $DesktopLink $ExeDest $IcoDest
}

# Register .pascoplot file association for current user (no Admin required)
New-Item -Path "HKCU:\Software\Classes\.pascoplot" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\.pascoplot" -Name "(Default)" -Value "PascoPlot.Session"
New-Item -Path "HKCU:\Software\Classes\PascoPlot.Session\DefaultIcon" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\PascoPlot.Session" -Name "(Default)" -Value "PascoPlot Session"
Set-ItemProperty -Path "HKCU:\Software\Classes\PascoPlot.Session\DefaultIcon" -Name "(Default)" -Value "`"$IcoDest`",0"
New-Item -Path "HKCU:\Software\Classes\PascoPlot.Session\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\PascoPlot.Session\shell\open\command" -Name "(Default)" -Value "`"$ExeDest`" `"%1`""

Write-Host ""
Write-Host "Installed PascoPlot to $InstallDir."
Write-Host "Launch from the Start Menu, double-click any .pascoplot file, or open a new terminal and run 'pascoplot'."
