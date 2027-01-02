#Requires -Version 5.1
<#
.SYNOPSIS
    Starts the TinyASR OpenAI-compatible server.

.DESCRIPTION
    Launches tinyasr-server.exe detached from this shell, waits until the HTTP port answers, and prints
    the address it is listening on. Everything the server logs goes to logs\server.log.

    The console is cleared when the script finishes, so only the final status stays on screen.

.PARAMETER Config
    Path to a configuration file. Defaults to tinyasr.toml next to this script.

.PARAMETER Port
    Overrides the port from the configuration file.

.PARAMETER ApiKey
    Overrides the API key from the configuration file. When set, requests must send
    `Authorization: Bearer <key>`.

.PARAMETER Foreground
    Runs the server in this window instead of detaching it (Ctrl+C stops it).

.PARAMETER Timeout
    Seconds to wait for the server to accept connections. Default 120 (the first run inflates the models).

.EXAMPLE
    .\start.ps1
.EXAMPLE
    .\start.ps1 -Port 9000 -ApiKey "s3cret"
#>
[CmdletBinding()]
param(
    [string]$Config,
    [int]$Port = 0,
    [string]$ApiKey,
    [switch]$Foreground,
    [int]$Timeout = 120
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
if (-not $Config) { $Config = Join-Path $root 'tinyasr.toml' }
$exe = Join-Path $root 'server\target\release\tinyasr-server.exe'
$logDir = Join-Path $root 'logs'
$logFile = Join-Path $logDir 'server.log'
$pidFile = Join-Path $root '.server.pid'

function Show-Final {
    param([string[]]$Lines, [string]$Title)
    Clear-Host
    Write-Host $Title -ForegroundColor Cyan
    Write-Host ('=' * [Math]::Max(1, $Title.Length)) -ForegroundColor DarkGray
    foreach ($l in $Lines) { Write-Host $l }
}

# The name the display name of the inbound rule that keeps this port on the local subnet.
$FirewallRuleName = 'TinyASR Server LAN 8178'

# The address other machines on this network use: the IPv4 of the interface holding the default route.
function Get-LanAddress {
    $cand = @(Get-NetIPConfiguration -ErrorAction SilentlyContinue | Where-Object {
            $_.IPv4Address -and $_.IPv4Address.IPAddress -notlike '169.254.*' -and
            $_.IPv4DefaultGateway -and $_.IPv4DefaultGateway.NextHop
        })
    if ($cand.Count -eq 0) { return $null }
    $c = $cand[0]
    $ip = [string]$c.IPv4Address.IPAddress
    $prefix = [int]$c.IPv4Address.PrefixLength
    if ($prefix -lt 0 -or $prefix -gt 32) { $prefix = 24 }
    $bytes = [System.Net.IPAddress]::Parse($ip).GetAddressBytes()
    $masks = @(0, 128, 192, 224, 240, 248, 252, 254, 255)
    $net = New-Object 'byte[]' 4
    for ($i = 0; $i -lt 4; $i++) {
        $bits = $prefix - ($i * 8)
        if ($bits -lt 0) { $bits = 0 }
        if ($bits -gt 8) { $bits = 8 }
        $net[$i] = $bytes[$i] -band $masks[$bits]
    }
    [pscustomobject]@{ IP = $ip; Prefix = $prefix; Subnet = ($net -join '.'); Iface = [string]$c.InterfaceAlias }
}

# Whether the inbound rule exists and is on. Read-only; an empty result just means "not installed".
# A missing -DisplayName makes the cmdlet throw, so silence it and read the empty result as "missing".
function Get-FirewallState {
    param([string]$Name)
    try {
        $r = @(Get-NetFirewallRule -DisplayName $Name -ErrorAction SilentlyContinue)
        if ($r.Count -eq 0) { return 'missing' }
        $r = $r[0]
        $a = $r | Get-NetFirewallAddressFilter
        $p = $r | Get-NetFirewallPortFilter
        $remote = @($a.RemoteAddress) | Where-Object { $_ -and $_ -ne 'Any' }
        $state = "installed ($($r.Action), $($p.Protocol)/$($p.LocalPort), profile=$($r.Profile), enabled=$($r.Enabled))"
        if ($remote.Count -gt 0) { $state += ", remote=$($remote -join ',')" } else { $state += ', remote=Any' }
        return $state
    }
    catch { return 'unknown' }
}

try {
    if (-not (Test-Path -LiteralPath $exe)) {
        Show-Final -Title 'TinyASR server: cannot start' -Lines @(
            "The executable is missing: $exe",
            'Build it first with:  cd server; cargo build --release'
        )
        exit 1
    }
    if (-not (Test-Path -LiteralPath $Config)) {
        Show-Final -Title 'TinyASR server: cannot start' -Lines @("Configuration file not found: $Config")
        exit 1
    }

    # Already running?
    $running = Get-Process -Name 'tinyasr-server' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($root, 'OrdinalIgnoreCase') }
    if ($running) {
        Show-Final -Title 'TinyASR server: already running' -Lines @(
            "PID $($running.Id -join ', ') is already serving this project.",
            'Run .\stop.ps1 first, or use the server as it is.'
        )
        exit 0
    }

    if (-not (Test-Path -LiteralPath $logDir)) { New-Item -ItemType Directory -Path $logDir | Out-Null }
    if (Test-Path -LiteralPath $logFile) { Remove-Item -LiteralPath $logFile -Force }

    $args = @('--config', $Config)
    if ($Port -gt 0) { $args += @('--port', $Port) }
    if ($ApiKey) { $args += @('--api-key', $ApiKey) }

    $bound = if ($Port -gt 0) { $Port } else { 8178 }
    # Read the port back from the config when it was not overridden, so the health check hits the right one.
    if ($Port -le 0) {
        $m = Select-String -LiteralPath $Config -Pattern '^\s*port\s*=\s*(\d+)' | Select-Object -First 1
        if ($m) { $bound = [int]$m.Matches[0].Groups[1].Value }
    }
    # The host likewise, so the report only names a LAN address when the server is really bound to one.
    $cfgHost = '127.0.0.1'
    $hm = Select-String -LiteralPath $Config -Pattern '^\s*host\s*=\s*"([^"]*)"' | Select-Object -First 1
    if ($hm) { $cfgHost = $hm.Matches[0].Groups[1].Value }

    $started = Get-Date
    if ($Foreground) {
        & $exe @args
        exit $LASTEXITCODE
    }

    $proc = Start-Process -FilePath $exe -ArgumentList $args -WorkingDirectory $root `
        -RedirectStandardOutput $logFile -RedirectStandardError (Join-Path $logDir 'server.err.log') `
        -WindowStyle Hidden -PassThru
    $proc.Id | Set-Content -LiteralPath $pidFile -Encoding ascii

    # Wait for the port to answer.
    $deadline = (Get-Date).AddSeconds($Timeout)
    $ready = $false
    $lastError = ''
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 400
        if ($proc.HasExited) {
            $lastError = "the process exited with code $($proc.ExitCode)"
            break
        }
        try {
            $h = Invoke-RestMethod -Uri "http://127.0.0.1:$bound/health" -TimeoutSec 2
            if ($h.status -eq 'ok') { $ready = $true; break }
        } catch { $lastError = $_.Exception.Message }
    }

    if (-not $ready) {
        if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
        $tail = if (Test-Path -LiteralPath $logFile) { (Get-Content -LiteralPath $logFile -Tail 5) -join "`n" } else { '(no log)' }
        Show-Final -Title 'TinyASR server: failed to start' -Lines @(
            "It did not become ready within ${Timeout}s. Last error: $lastError",
            '',
            'Last log lines:',
            $tail
        )
        exit 1
    }

    $waited = [int]((Get-Date) - $started).TotalMilliseconds
    $h = Invoke-RestMethod -Uri "http://127.0.0.1:$bound/health" -TimeoutSec 5
    $lines = @(
        "PID            : $($proc.Id)",
        "Base URL       : http://127.0.0.1:$bound/v1",
        "Health         : http://127.0.0.1:$bound/health",
        "Models         : $($h.models -join ', ')   (send model=tinyasr or model=whisper-1)",
        "Language auto  : $($h.auto_languages -join ', ')",
        ('Threads        : {0}' -f [int]$h.threads),
        "Ready in       : ${waited}ms",
        "Log            : $logFile"
    )

    # LAN access, when the server is bound beyond loopback.
    $lan = Get-LanAddress
    if ($lan -and $cfgHost -notin @('127.0.0.1', 'localhost', '::1')) {
        $fw = Get-FirewallState -Name $FirewallRuleName
        $lines += @(
            '',
            "LAN Base URL     : http://$($lan.IP):$bound/v1",
            "LAN endpoint     : POST http://$($lan.IP):$bound/v1/audio/transcriptions",
            "LAN interface    : $($lan.Iface)   $($lan.IP)/$($lan.Prefix)   subnet $($lan.Subnet)/$($lan.Prefix)",
            "Firewall rule    : $fw"
        )
        if ($fw -eq 'missing') {
            $lines += "                 run the elevated command in README.md to allow it from the subnet only"
        }
    }

    $lines += @('', 'Stop it with .\stop.ps1   -   test it with .\test-api.ps1')
    Show-Final -Title 'TinyASR server: running' -Lines $lines
    exit 0
}
catch {
    Show-Final -Title 'TinyASR server: error' -Lines @($_.Exception.Message)
    exit 1
}