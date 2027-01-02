<#
.SYNOPSIS
    Builds VoxType: the Rust backend and the Qt 6 interface.

.DESCRIPTION
    Everything this needs already lives inside the repository or inside the Visual Studio installation,
    so nothing is installed system-wide and no environment variable is left behind.

    Required, and located automatically:
      - Visual Studio 2022 Build Tools with the "Desktop development with C++" workload. This supplies
        the MSVC x64 compiler, the Windows SDK, and the copies of CMake and Ninja under
        Common7\IDE\CommonExtensions\Microsoft\CMake.
      - Rust, stable, target x86_64-pc-windows-msvc.
      - Qt 6.5 or newer for msvc2022_64. Default location is .deps\qt\6.8.3\msvc2022_64 inside the
        repository; pass -QtDir to point somewhere else.

    Produces:
      desktop\target\release\tinyasr-backend.exe   every behaviour the application has
      frontend\build\VoxType.exe           the window, the tray and the caption

.EXAMPLE
    .\build-desktop.ps1
    .\build-desktop.ps1 -Dev
    .\build-desktop.ps1 -QtDir D:\Qt\6.8.3\msvc2022_64 -SkipBackend
#>
[CmdletBinding()]
param(
    [switch]$Dev,
    [string]$QtDir,
    [switch]$SkipBackend,
    [switch]$SkipFrontend
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = $PSScriptRoot
$scratch = Join-Path $root '.scratch'
if (-not (Test-Path $scratch)) { New-Item -ItemType Directory -Path $scratch -Force | Out-Null }
$log = Join-Path $scratch 'build.log'
Set-Content -Path $log -Value "VoxType build $(Get-Date -Format o)"

# The recognition runtime is a submodule. A clone taken without --recursive leaves the directory empty,
# and the resulting cargo error ("no such package") says nothing about what is actually wrong, so it is
# checked here where the remedy can be printed.
$runtimeManifest = Join-Path $root 'runtime\Cargo.toml'
if (-not (Test-Path $runtimeManifest)) {
    Clear-Host
    Write-Host 'VoxType build FAILED' -ForegroundColor Red
    Write-Host '  The TinyASR runtime in .\runtime is missing - it is a Git submodule.' -ForegroundColor Red
    Write-Host '' -ForegroundColor Red
    Write-Host '  Fetch it with:' -ForegroundColor Yellow
    Write-Host '      git submodule update --init --recursive' -ForegroundColor Yellow
    Write-Host '' -ForegroundColor Red
    Write-Host '  Or clone the whole repository with:' -ForegroundColor Yellow
    Write-Host '      git clone --recursive https://github.com/Tyosx/TinyASR-VoxType.git' -ForegroundColor Yellow
    exit 1
}

function Find-VcVars {
    $bases = @("${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022", "${env:ProgramFiles}\Microsoft Visual Studio\2022")
    foreach ($base in $bases) {
        if (-not $base -or -not (Test-Path $base)) { continue }
        foreach ($edition in @('BuildTools', 'Community', 'Professional', 'Enterprise')) {
            $candidate = Join-Path $base "$edition\VC\Auxiliary\Build\vcvars64.bat"
            if (Test-Path $candidate) { return $candidate }
        }
    }
    return $null
}

function Import-VcEnvironment {
    param([string]$VcVars)
    # vcvars64.bat only changes the shell that runs it. Running it in cmd and reading back what it set
    # puts the compiler, the SDK and the libraries into this session without touching the machine.
    $dump = Join-Path $scratch 'vcvars.txt'
    cmd.exe /c "`"$VcVars`" >nul 2>&1 && set" | Out-File -FilePath $dump -Encoding utf8
    foreach ($line in Get-Content $dump) {
        if ($line -match '^([^=]+)=(.*)$') {
            Set-Item -Path ("Env:" + $matches[1]) -Value $matches[2]
        }
    }
    Remove-Item $dump -ErrorAction SilentlyContinue
}

function Step {
    param([string]$Label, [string]$File, [string[]]$Arguments, [string]$WorkingDirectory)
    Add-Content -Path $log -Value "`n=== $Label ==="
    # cargo and cmake report progress on stderr. With ErrorActionPreference set to Stop that turns a
    # progress line into a terminating error, so the preference is relaxed for the duration of the call
    # and the exit code is what decides success.
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    if ($WorkingDirectory) { Push-Location $WorkingDirectory }
    try {
        & $File @Arguments 2>&1 | Out-File -FilePath $log -Append -Encoding utf8
        $code = $LASTEXITCODE
    }
    finally {
        if ($WorkingDirectory) { Pop-Location }
        $ErrorActionPreference = $previous
    }
    if ($null -eq $code -or $code -ne 0) { throw "$Label failed with exit code $code" }
    Write-Host "  $Label" -ForegroundColor DarkGray
}

$produced = [ordered]@{}
$started = Get-Date

try {
    $vcvars = Find-VcVars
    if (-not $vcvars) { throw 'Visual Studio 2022 Build Tools with the C++ workload were not found.' }

    # vcvars64.bat sits at <VS>\VC\Auxiliary\Build, so the installation root is three levels up.
    $vsRoot = (Get-Item $vcvars).Directory.Parent.Parent.Parent.FullName
    $cmake = Join-Path $vsRoot 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
    if (-not (Test-Path $cmake)) { throw "CMake was not found under $vsRoot" }

    if (-not $QtDir) { $QtDir = Join-Path $root '.deps\qt\6.8.3\msvc2022_64' }
    if (-not (Test-Path (Join-Path $QtDir 'lib\cmake\Qt6'))) {
        throw "Qt 6 was not found at $QtDir. Install it with aqtinstall, or pass -QtDir."
    }

    $profileName = if ($Dev) { 'dev' } else { 'release' }
    $buildType = if ($Dev) { 'Debug' } else { 'Release' }

    Import-VcEnvironment -VcVars $vcvars

    # The interface and the backend it drives both live in frontend\build. CMake creates that directory, but
    # the backend is copied in before CMake runs, and a fresh clone has never run it - Copy-Item does not
    # create a missing directory, so the first build of a clone stopped here.
    $buildDir = Join-Path $root 'frontend\build'
    if (-not (Test-Path $buildDir)) { New-Item -ItemType Directory -Path $buildDir -Force | Out-Null }

    if (-not $SkipBackend) {
        Step -Label 'Rust backend' -File 'cargo' `
             -Arguments @('build', '--profile', $profileName, '--bin', 'tinyasr-backend') `
             -WorkingDirectory (Join-Path $root 'desktop')
        $produced['backend'] = Join-Path $root "desktop\target\$profileName\tinyasr-backend.exe"
        # The interface looks for the backend beside itself, so the two travel together. This is not part of
        # the frontend build: a backend-only run has to leave the pair matched too, or the interface keeps
        # running yesterday's backend and every test is run against the wrong binary.
        Copy-Item $produced['backend'] -Destination (Join-Path $buildDir 'tinyasr-backend.exe') -Force
    }

    if (-not $SkipFrontend) {
        $ninja = Join-Path $vsRoot 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe'
        # A cache written by another compiler or another Qt has to go, or CMake keeps the stale values.
        $cacheFile = Join-Path $buildDir 'CMakeCache.txt'
        if (Test-Path $cacheFile) {
            $cached = Select-String -Path $cacheFile -Pattern '^CMAKE_CXX_COMPILER:FILEPATH=(.*)$'
            if (-not $cached -or -not (Test-Path $cached.Matches[0].Groups[1].Value)) {
                Remove-Item $buildDir -Recurse -Force
            }
        }
        Step -Label 'Configure the interface' -File $cmake `
             -Arguments @('-S', (Join-Path $root 'frontend'), '-B', $buildDir, '-G', 'Ninja',
                          "-DCMAKE_BUILD_TYPE=$buildType", "-DCMAKE_PREFIX_PATH=$QtDir",
                          # CMakeLists reads its own QT_DIR and fails outright when that is missing, so
                          # -QtDir has to reach it by name; CMAKE_PREFIX_PATH alone does not override it.
                          "-DQT_DIR=$QtDir",
                          "-DCMAKE_MAKE_PROGRAM=$ninja")
        Step -Label 'Build the interface' -File $cmake -Arguments @('--build', $buildDir, '--config', $buildType)
        $produced['frontend'] = Join-Path $buildDir 'VoxType.exe'
    }
}
catch {
    Clear-Host
    Write-Host 'VoxType build FAILED' -ForegroundColor Red
    Write-Host "  $($_.Exception.Message)" -ForegroundColor Red
    Write-Host "  full log: $log"
    exit 1
}

Clear-Host
Write-Host 'VoxType build succeeded' -ForegroundColor Green
foreach ($key in $produced.Keys) {
    $path = $produced[$key]
    if (Test-Path $path) {
        $size = (Get-Item $path).Length
        Write-Host ("  {0,-9} {1}  ({2:N0} bytes)" -f $key, $path, $size)
    }
    else {
        Write-Host ("  {0,-9} {1}  (missing)" -f $key, $path) -ForegroundColor Yellow
    }
}
Write-Host ("  {0:N1} s" -f ((Get-Date) - $started).TotalSeconds)