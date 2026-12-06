#Requires -Version 5.1
<#
.SYNOPSIS
    Builds ASCII Reef for Windows: dist\AsciiReef.scr (x64),
    dist\AsciiReef-arm64.scr and dist\AsciiReef-Setup-<version>.exe.

.DESCRIPTION
    Release builds with cargo for x64 and ARM64, then the installer with
    Inno Setup 6 (ISCC). Old files in dist\ are deleted first. Pass
    -NoInstaller to stop after the .scr files. Set ISCC to the compiler's
    path if it isn't in a standard place.
#>
param(
    [switch]$NoInstaller
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$dist = Join-Path $root 'dist'

function Invoke-Native {
    # cargo and ISCC report progress on stderr; only the exit code matters
    $exe = $args[0]
    $rest = @($args | Select-Object -Skip 1)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & $exe @rest
    $code = $LASTEXITCODE
    $ErrorActionPreference = $previous
    if ($code -ne 0) { throw "$exe exited with $code" }
}

$cargoToml = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw 'No version in Cargo.toml' }
$version = $Matches[1]
Write-Host "ASCII Reef $version"

if (Test-Path -LiteralPath $dist) {
    Get-ChildItem -LiteralPath $dist -File | Remove-Item -Force
} else {
    New-Item -ItemType Directory -Path $dist | Out-Null
}

# x64, and native ARM64 for Snapdragon PCs (which would otherwise run the
# x64 file under emulation). The installer picks the right one.
$targets = @(
    @{ Triple = 'x86_64-pc-windows-msvc'; File = 'AsciiReef.scr' },
    @{ Triple = 'aarch64-pc-windows-msvc'; File = 'AsciiReef-arm64.scr' }
)
$installed = @(& rustup target list --installed)
foreach ($t in $targets) {
    if ($installed -notcontains $t.Triple) {
        throw "The Rust target $($t.Triple) is missing. Add it with: rustup target add $($t.Triple)"
    }
}

Push-Location $root
try {
    foreach ($t in $targets) {
        try {
            Invoke-Native cargo build --release --locked --bin AsciiReef --target $t.Triple
        } catch {
            if ($t.Triple -like 'aarch64*') {
                throw "$_. The ARM64 build also needs the MSVC ARM64 build tools (Visual Studio Installer, Individual components: MSVC Build Tools for ARM64)."
            }
            throw
        }
    }
} finally {
    Pop-Location
}

foreach ($t in $targets) {
    $scr = Join-Path $dist $t.File
    Copy-Item -LiteralPath (Join-Path $root "target\$($t.Triple)\release\AsciiReef.exe") -Destination $scr
    Write-Host "built $scr"
}

Copy-Item -LiteralPath (Join-Path $root 'NOTICE') -Destination (Join-Path $dist 'NOTICE.txt')
Copy-Item -LiteralPath (Join-Path $root 'assets\hand-tracking\LICENSE') -Destination (Join-Path $dist 'Hand-Tracking-LICENSE.txt')

if (-not $NoInstaller) {
    $candidates = @(
        $env:ISCC,
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
    $iscc = @($candidates)[0]
    if (-not $iscc) {
        throw 'Inno Setup 6 not found. Install it (winget install JRSoftware.InnoSetup) or set ISCC to ISCC.exe.'
    }
    Invoke-Native $iscc /Q "/DAppVersion=$version" "/O$dist" (Join-Path $root 'installer\AsciiReef.iss')
    Write-Host "built $(Join-Path $dist "AsciiReef-Setup-$version.exe")"
}

Get-ChildItem -LiteralPath $dist -File | ForEach-Object {
    $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    '{0}  {1}  ({2:N0} bytes)' -f $hash, $_.Name, $_.Length
}
