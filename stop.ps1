#Requires -Version 5.1
<#
.SYNOPSIS
    Stops the TinyASR server started by start.ps1.

.DESCRIPTION
    Stops only the tinyasr-server process that belongs to this project folder: it is identified by its
    recorded PID, or by the path of its executable. Unrelated tinyasr-server processes are left alone.

    The console is cleared when the script finishes, so only the final status stays on screen.

.PARAMETER Timeout
    Seconds to wait for a graceful exit before the process is killed. Default 10.

.PARAMETER Force
    Kill the process straight away instead of letting it shut down on its own.

.EXAMPLE
    .\stop.ps1
#>
[CmdletBinding()]
param(
    [int]$Timeout = 10,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$pidFile = Join-Path $root '.server.pid'
$exe = Join-Path $root 'server\target\release\tinyasr-server.exe'

function Show-Final {
    param([string[]]$Lines, [string]$Title)
    Clear-Host
    Write-Host $Title -ForegroundColor Cyan
    Write-Host ('=' * [Math]::Max(1, $Title.Length)) -ForegroundColor DarkGray
    foreach ($l in $Lines) { Write-Host $l }
}

try {
    # Resolve the target: the recorded PID if it still matches, otherwise the project's own executable.
    $targets = @()
    if (Test-Path -LiteralPath $pidFile) {
        $recorded = (Get-Content -LiteralPath $pidFile -ErrorAction SilentlyContinue | Select-Object -First 1)
        if ($recorded -match '^\d+$') {
            $p = Get-Process -Id ([int]$recorded) -ErrorAction SilentlyContinue
            if ($p -and $p.ProcessName -eq 'tinyasr-server') { $targets += $p }
        }
    }
    if (-not $targets) {
        $targets = @(Get-Process -Name 'tinyasr-server' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -and $_.Path.StartsWith($root, 'OrdinalIgnoreCase') })
    }

    if (-not $targets) {
        Remove-Item -LiteralPath $pidFile -Force -ErrorAction SilentlyContinue
        Show-Final -Title 'TinyASR server: not running' -Lines @('No tinyasr-server process from this folder is running.')
        exit 0
    }

    $ids = @($targets | ForEach-Object { $_.Id })
    foreach ($p in $targets) {
        if (-not $Force) {
            # Closing the window sends CTRL_CLOSE_EVENT; a plain CloseMainWindow is a no-op for a hidden process,
            # so the process is left to notice on its own only when it owns a window. Fall through to the kill.
            if ($p.MainWindowHandle -ne 0) { [void]$p.CloseMainWindow() }
        }
    }

    if (-not $Force) {
        $deadline = (Get-Date).AddSeconds($Timeout)
        while ((Get-Date) -lt $deadline) {
            $alive = @(Get-Process -Id $ids -ErrorAction SilentlyContinue)
            if ($alive.Count -eq 0) { break }
            Start-Sleep -Milliseconds 250
        }
    }

    $alive = @(Get-Process -Id $ids -ErrorAction SilentlyContinue)
    if ($alive.Count -gt 0) {
        Stop-Process -Id $ids -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 300
        $alive = @(Get-Process -Id $ids -ErrorAction SilentlyContinue)
    }

    Remove-Item -LiteralPath $pidFile -Force -ErrorAction SilentlyContinue

    $logFile = Join-Path $root 'logs\server.log'
    $tail = @()
    if (Test-Path -LiteralPath $logFile) { $tail = @(Get-Content -LiteralPath $logFile -Tail 3) }

    if ($alive.Count -eq 0) {
        Show-Final -Title 'TinyASR server: stopped' -Lines @(
            "Stopped PID $($ids -join ', ').",
            '',
            $(if ($tail.Count) { 'Last log lines:'; $tail } else { '(no log)' })
        )
        exit 0
    }
    Show-Final -Title 'TinyASR server: could not stop' -Lines @("Still running: PID $($alive.Id -join ', ')")
    exit 1
}
catch {
    Show-Final -Title 'TinyASR server: error' -Lines @($_.Exception.Message)
    exit 1
}