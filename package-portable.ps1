#Requires -Version 5.1
<#
.SYNOPSIS
    Build the portable VoxType package.

.DESCRIPTION
    Collects everything the application needs into .\dist\VoxType so the folder can be copied
    anywhere and run from Explorer with nothing installed: the interface, the backend that drives it, the
    standalone HTTP server, the Qt runtime the interface links against, and the recognizers.

    Nothing is installed system-wide and no setting outside this folder is changed. The Qt runtime comes
    from `windeployqt` and is then trimmed to what the interface actually loads - it paints its own icons
    and reads no image files, so the image and SVG plugins it would otherwise copy are dropped.

.PARAMETER SkipBuild
    Package the binaries that are already built instead of building them first.

.EXAMPLE
    .\package-portable.ps1
    .\package-portable.ps1 -SkipBuild
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$QtDir = '',
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
# Defaults are resolved here and not in the parameter list: $PSScriptRoot is still empty there.
if (-not $QtDir) { $QtDir = Join-Path $root '.deps\qt\6.8.3\msvc2022_64' }
if (-not $OutDir) { $OutDir = Join-Path $root 'dist\VoxType' }
$log = Join-Path $root '.scratch\package.log'
Set-Content -Path $log -Value '' -Encoding UTF8

function Step([string]$Label, [scriptblock]$Body) {
    Write-Host "  $Label"
    try { & $Body } catch {
        Add-Content -Path $log -Value "$Label failed: $_" -Encoding UTF8
        throw "$Label failed - see $log"
    }
}

$clear = { Clear-Host }

try {
    if (-not $SkipBuild) {
        Step 'Build the application' {
            & (Join-Path $root 'build-desktop.ps1') | Out-Null
            if ($LASTEXITCODE -ne 0) { throw 'the build reported a failure' }
        }
    }

    $frontend = Join-Path $root 'frontend\build\VoxType.exe'
    $backend = Join-Path $root 'desktop\target\release\tinyasr-backend.exe'
    $server = Join-Path $root 'server\target\release\tinyasr-server.exe'
    foreach ($pair in @(@('the interface', $frontend), @('the backend', $backend), @('the server', $server))) {
        if (-not (Test-Path $pair[1])) { throw "$($pair[0]) is missing: $($pair[1])`nrun .\build-desktop.ps1 first" }
    }

    Step 'Empty the package folder' {
        if (Test-Path $OutDir) { Remove-Item $OutDir -Recurse -Force }
        New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
    }

    Step 'Copy the applications' {
        Copy-Item $frontend, $backend, $server -Destination $OutDir
        # The server and the backend read the same configuration, so the package carries one copy.
        Copy-Item (Join-Path $root 'tinyasr.toml') -Destination $OutDir
    }

    Step 'Deploy the Qt runtime' {
        $deploy = Join-Path $QtDir 'bin\windeployqt.exe'
        if (-not (Test-Path $deploy)) { throw "windeployqt is not at $deploy" }
        $env:PATH = (Join-Path $QtDir 'bin') + ';' + $env:PATH
        $exe = Join-Path $OutDir 'VoxType.exe'
        # No --exclude-plugins: the categories it accepts differ between Qt builds, and the trim below is
        # checked against what actually landed rather than against a list that has to stay current.
        # --compiler-runtime puts the C runtime DLLs beside the executable, which is what makes the folder
        # portable; without it windeployqt leaves an installer that the user has to run first.
        $deployArgs = @('--release', '--compiler-runtime', '--no-translations', '--no-system-d3d-compiler', '--no-opengl-sw', $exe)
        # windeployqt writes ordinary progress to stderr, and under `Stop` that reads as a failure. Its exit
        # code is the only thing that says whether it worked.
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $out = & $deploy @deployArgs 2>&1
        $ErrorActionPreference = $previous
        $out | Out-File -FilePath $log -Append -Encoding UTF8
        if ($LASTEXITCODE -ne 0) { throw "windeployqt exited with $LASTEXITCODE" }

        # --compiler-runtime only copies the C runtime when it can find a redistributable to copy from, and
        # on this machine it does not: the folder came out holding no vcruntime DLL at all, although all
        # three executables import one and the allowlist below already permits it. Without these the folder
        # runs only on a Windows that happens to have the redistributable installed, which is not portable.
        # These three are what the import tables of VoxType.exe, tinyasr-backend.exe and tinyasr-server.exe
        # actually name; concrt140.dll is allowed but not imported, so it is not copied.
        $sys = Join-Path $env:SystemRoot 'System32'
        foreach ($dll in @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll')) {
            $from = Join-Path $sys $dll
            $to = Join-Path $OutDir $dll
            if (-not (Test-Path -LiteralPath $from)) { throw "$dll is not in $sys; the C runtime cannot be bundled" }
            if (-not (Test-Path -LiteralPath $to)) {
                Copy-Item -LiteralPath $from -Destination $to
                Write-Host ("      bundled  $dll")
            }
        }
    }

    # The interface links QtNetwork but never opens a TLS connection, paints every icon itself and reads no
    # image files. Everything below is therefore dead weight in a package that is meant to stay small.
    #
    # The directories are looked for wherever windeployqt put them: beside the executable, or under a
    # `plugins` folder, depending on how the build was configured.
    Step 'Keep only what the application loads' {
        # An allowlist, not a denylist. `windeployqt` copies everything a Qt build might use, and a package
        # that is meant to be small has to say what it needs rather than subtract. The interface paints its
        # own icons and reads no image files, opens no TLS connection and uses no D3D compiler, so anything
        # not on this list is weight it will never touch.
        $allowDll = @(
            'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Widgets.dll', 'Qt6Network.dll',
            'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll', 'concrt140.dll'
        )
        # The platform plugin the window is drawn with, and the style it is styled with.
        $allowDir = @('models', 'cache', 'logs', 'licences', 'plugins', 'platforms', 'styles', 'generic')

        $removed = @()
        Get-ChildItem $OutDir -Recurse -File -ErrorAction SilentlyContinue | Where-Object {
            $_.Extension -in @('.dll', '.exe') -and
            $_.Name -notin @('VoxType.exe', 'tinyasr-backend.exe', 'tinyasr-server.exe') -and
            $allowDll -notcontains $_.Name -and
            # A plugin is allowed by the category it sits in, not by name: the set Qt deploys differs
            # between builds, and deleting `qwindows.dll` would leave a package that cannot open a window.
            $allowDir -notcontains $_.Directory.Name
        } | ForEach-Object {
            $relative = $_.FullName.Substring($OutDir.Length).TrimStart('\')
            Remove-Item $_.FullName -Force
            $removed += $relative
        }
        Get-ChildItem $OutDir -Directory -ErrorAction SilentlyContinue |
            Where-Object { $allowDir -notcontains $_.Name } |
            ForEach-Object {
                $removed += "$($_.Name)/"
                Remove-Item $_.FullName -Recurse -Force
            }
        # A plugin category that ended up empty confuses Qt's search for no good reason.
        Get-ChildItem $OutDir -Recurse -Directory -ErrorAction SilentlyContinue |
            Where-Object { -not (Get-ChildItem $_.FullName -Recurse -File -ErrorAction SilentlyContinue) } |
            ForEach-Object { Remove-Item $_.FullName -Recurse -Force }

        if ($removed.Count) { Write-Host ('      dropped ' + (($removed | Select-Object -Unique) -join ', ')) }
        $kept = Get-ChildItem $OutDir -Recurse -File -Filter '*.dll' -ErrorAction SilentlyContinue | ForEach-Object { $_.Name }
        Write-Host ('      kept   ' + (($kept | Sort-Object) -join ', '))
    }

    Step 'Copy the recognizers' {
        $models = Join-Path $OutDir 'models'
        New-Item -ItemType Directory -Path $models -Force | Out-Null
        # The files already downloaded, copied rather than downloaded again.
        foreach ($m in @('ar.tzf.gz', 'en-ru-uk.tzf.gz', 'tinylid.bin.gz', 'silero_vad.onnx.gz', 'tinypar.tpar.gz')) {
            $src = Join-Path $root $m
            if (Test-Path $src) { Copy-Item $src -Destination $models } else { Write-Warning "missing model $m" }
        }
        New-Item -ItemType Directory -Path (Join-Path $OutDir 'cache') -Force | Out-Null
        New-Item -ItemType Directory -Path (Join-Path $OutDir 'logs') -Force | Out-Null

        # The configuration in the package points at its own folders rather than at wherever it was built.
        # Written without a byte-order mark on purpose: PowerShell 5.1's `-Encoding UTF8` adds one, and the
        # configuration parser reads that mark as part of the first key and rejects the file.
        $toml = Join-Path $OutDir 'tinyasr.toml'
        $text = [System.IO.File]::ReadAllText($toml)
        $text = $text -replace '(?m)^dir\s*=\s*"\."', 'dir = "models"'
        $text = $text -replace '(?m)^cache_dir\s*=\s*"\.cache"', 'cache_dir = "cache"'
        [System.IO.File]::WriteAllText($toml, $text, (New-Object System.Text.UTF8Encoding($false)))
    }

    Step 'Write the licences' {
        # The application is source-available under a custom licence and links Qt under the LGPL, so the
        # and the component list that go with that - a folder someone unzips and runs needs to answer
        # "what is this and what am I allowed to do with it" without the source tree beside it.
        $lic = Join-Path $OutDir 'licences'
        New-Item -ItemType Directory -Path $lic -Force | Out-Null
        Copy-Item (Join-Path $root 'LICENSE') -Destination $lic -Force
        Copy-Item (Join-Path $root 'THIRD-PARTY-NOTICES.md') -Destination $lic -Force
        # The bill of materials Qt ships for the exact build the DLLs came from.
        $sbom = Join-Path $QtDir 'sbom\qtbase-6.8.3.spdx'
        if (Test-Path $sbom) {
            Copy-Item $sbom -Destination $lic -Force
        } else {
            Write-Warning "      no Qt SBOM at $sbom; the package will list Qt's licence without the component list"
        }
    }

    Step 'Write the readme' {
        $size = [math]::Round(((Get-ChildItem $OutDir -Recurse -File | Measure-Object -Property Length -Sum).Sum / 1MB), 1)
        $readme = @"
VoxType
===============

Run VoxType.exe. Nothing else needs to be installed: the interface, the backend it drives, the
HTTP server, the Qt runtime and the recognizers are all in this folder.

  VoxType.exe   the window, the tray and the recording indicator
  tinyasr-backend.exe   microphone capture, recognition, hotkeys, text insertion, server control
  tinyasr-server.exe    the same recognition engine behind the OpenAI-compatible HTTP API
  tinyasr.toml          one configuration, read by both the server and the desktop backend
  models\               the recognizers: Arabic, English/Russian/Ukrainian, VAD, language ID, punctuation
  cache\                uncompressed copies of the models, written on first use
  logs\                 the server's log

Starting the API server
-----------------------
The interface starts and stops it; or run it directly:

    tinyasr-server.exe

It then answers on http://127.0.0.1:8178 and, when the configuration binds to 0.0.0.0, on the local
network as well. See README.md at the top of the source tree for the endpoints and the clients they take.

First recording
---------------
The first dictation loads a recognizer and takes a few seconds. After that the model stays loaded and a
recording starts as soon as the shortcut is pressed. Ctrl+Alt+Space starts and stops it; Escape cancels.

Licensing
---------
Qt 6.8.3 is used under the GNU Lesser General Public License v3. The Qt runtime in this folder is the
unmodified release build; the source of the used modules is available at https://download.qt.io/.
VoxType's own code is source-available, not OSI-approved open source: a custom licence that reproduces
Apache-2.0 verbatim and adds the NA-STRICT-1.1.471 addendum, identified as
LicenseRef-Apache-2.0NA-Strict-1.1.471. The complete text is in the licences folder next to this file.
TinyASR itself is Apache-2.0.
"@
        Set-Content -Path (Join-Path $OutDir 'README.txt') -Value $readme -Encoding UTF8
        Write-Host "      package is $size MB"
    }

    Write-Host ''
    Write-Host "Portable package ready"
    Write-Host "  $OutDir"
    Write-Host ('  ' + ((Get-ChildItem $OutDir -File | ForEach-Object Name) -join ', '))
} catch {
    Write-Host ''
    Write-Host 'Packaging FAILED'
    Write-Host "  $_"
    & $clear
    exit 1
}

& $clear