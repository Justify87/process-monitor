#Requires -Version 7.0
param(
    [Parameter(Mandatory=$true)][string]$Executable,
    [switch]$ServiceMode
)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $Executable).Path
$dir = Join-Path ([IO.Path]::GetTempPath()) ('pm-smoke-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $dir | Out-Null
$socket = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$socket.Start()
$port = $socket.LocalEndpoint.Port
# Reserve a separate port while selecting it; release both before launching.
$childSocket = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$childSocket.Start()
$childPort = $childSocket.LocalEndpoint.Port
$childSocket.Stop()
$socket.Stop()
$token = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)).ToLowerInvariant()
$headers = @{ Authorization = "Bearer $token" }
$url = "http://127.0.0.1:$port"
$cfg = Join-Path $dir 'config.toml'
$system = [Environment]::SystemDirectory
$listenerScript = Join-Path $dir 'listener.ps1'
@'
param([int]$Port)
$ErrorActionPreference = 'Stop'
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $Port)
$listener.ExclusiveAddressUse = $true
$listener.Start()
try { while ($true) { Start-Sleep -Seconds 1 } } finally { $listener.Stop() }
'@ | Set-Content -LiteralPath $listenerScript -Encoding utf8NoBOM
@"
port = $port
token = "$token"
[[process]]
id = "ping"
name = "Ping test"
program = '$system\PING.EXE'
cwd = '$system'
args = ["-n", "120", "127.0.0.1"]
autostart = true
autorestart = true
[[process]]
id = "listener"
name = "Listener test"
program = '$system\WindowsPowerShell\v1.0\powershell.exe'
cwd = '$dir'
args = ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', '$listenerScript', '$childPort']
autostart = true
autorestart = false
"@ | Set-Content -LiteralPath $cfg -Encoding utf8NoBOM
$proc = $null
$installed = $false
$lastPid = $null
function Get-Entry {
    $items = Invoke-RestMethod -Uri "$url/api/processes" -Headers $headers -TimeoutSec 3
    return @($items | Where-Object { $_.id -eq 'ping' })[0]
}
function Wait-Entry([string]$phase, [int]$differentPid = 0) {
    $deadline = [DateTime]::UtcNow.AddSeconds(25)
    do {
        try {
            $entry = Get-Entry
            if ($entry.phase -eq $phase -and ($differentPid -eq 0 -or ($entry.root_pid -and $entry.root_pid -ne $differentPid))) { return $entry }
        } catch { }
        Start-Sleep -Milliseconds 250
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Timeout waiting for $phase (last state: $($entry | ConvertTo-Json -Compress))"
}
function Wait-Listener([int]$differentPid = 0) {
    $deadline = [DateTime]::UtcNow.AddSeconds(25)
    do {
        try {
            $items = Invoke-RestMethod -Uri "$url/api/processes" -Headers $headers -TimeoutSec 3
            $entry = @($items | Where-Object { $_.id -eq 'listener' })[0]
            if ($entry.phase -eq 'running' -and $entry.root_pid -and $entry.root_pid -ne $differentPid) {
                $bound = Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $childPort -State Listen -ErrorAction SilentlyContinue
                if ($bound.OwningProcess -contains $entry.root_pid) { return $entry.root_pid }
            }
        } catch { }
        Start-Sleep -Milliseconds 250
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'Child listener failed to bind'
}
function Act([string]$action) {
    Invoke-RestMethod -Method Post -Uri "$url/api/processes/ping/$action" -Headers $headers -TimeoutSec 5 | Out-Null
}
try {
    if ($ServiceMode) {
        if (Get-Service ProcessMonitor -ErrorAction SilentlyContinue) { throw 'Test requires a clean runner.' }
        # CI only: disposable runner; production uses a dedicated non-admin account.
        New-Service -Name ProcessMonitor -BinaryPathName ('"{0}" service "{1}"' -f $exe,$cfg) -StartupType Manual | Out-Null
        $installed = $true
        Start-Service ProcessMonitor
    } else {
        $proc = Start-Process -FilePath $exe -ArgumentList ('run "{0}"' -f $cfg) -PassThru -RedirectStandardOutput (Join-Path $dir 'stdout.log') -RedirectStandardError (Join-Path $dir 'stderr.log')
    }
    # A configured autostart must work without any HTTP action.
    $first = Wait-Entry running
    if (!$first.root_pid) { throw 'Autostart did not create a root PID' }
    $listenerPid = Wait-Listener
    $unauthorized = Invoke-WebRequest -Uri "$url/api/processes" -SkipHttpErrorCheck -TimeoutSec 5
    if ($unauthorized.StatusCode -ne 401) { throw 'API did not reject missing token' }
    $origin = Invoke-WebRequest -Uri "$url/api/processes" -Headers ($headers + @{ Origin = 'http://example.org' }) -SkipHttpErrorCheck -TimeoutSec 5
    if ($origin.StatusCode -ne 403) { throw 'API did not reject foreign origin' }
    $dashboardResponse = Invoke-WebRequest -Uri $url -TimeoutSec 5
    if ($dashboardResponse.Content -notmatch 'Process Monitor') { throw 'Dashboard unavailable' }
    $lastPid = $first.root_pid
    if (!$lastPid) { throw 'Expected a root PID' }
    Act start
    if ((Get-Entry).root_pid -ne $lastPid) { throw 'Duplicate start replaced root PID' }
    # Kill the child externally to exercise real autorestart rather than a manual restart.
    Stop-Process -Id $lastPid -Force
    $recovered = Wait-Entry running $lastPid
    if ($recovered.retries -ne 1) { throw 'Unexpected automatic restart count' }
    $lastPid = $recovered.root_pid
    Act restart
    $second = Wait-Entry running $lastPid
    if (Get-Process -Id $lastPid -ErrorAction SilentlyContinue) { throw 'Old root survived restart' }
    $lastPid = $second.root_pid
    Act stop
    Wait-Entry stopped | Out-Null
    Start-Sleep -Seconds 6
    if ((Get-Entry).phase -ne 'stopped') { throw 'Manual stop triggered auto-restart' }
    if (Get-Process -Id $lastPid -ErrorAction SilentlyContinue) { throw 'Root survived stop' }
    Act start
    $lastPid = (Wait-Entry running).root_pid
    if ($ServiceMode) {
        Stop-Service ProcessMonitor
        (Get-Service ProcessMonitor).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(25))
        if (Get-Process -Id $lastPid -ErrorAction SilentlyContinue) { throw 'Old root survived SCM Stopped' }
        if (Get-Process -Id $listenerPid -ErrorAction SilentlyContinue) { throw 'Listener survived SCM Stopped' }
        # Start again immediately; both children must produce a fresh generation.
        # The listener must bind the same exclusive port without overlap.
        Start-Service ProcessMonitor
        $next = Wait-Entry running $lastPid
        $lastPid = $next.root_pid
        $listenerPid = Wait-Listener $listenerPid
        Stop-Service ProcessMonitor
        (Get-Service ProcessMonitor).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(25))
        if (Get-Process -Id $lastPid -ErrorAction SilentlyContinue) { throw 'Root survived second SCM stop' }
        if (Get-Process -Id $listenerPid -ErrorAction SilentlyContinue) { throw 'Listener survived second SCM stop' }
    } else {
        # Abrupt supervisor exit must also kill its job-owned child.
        Stop-Process -Id $proc.Id -Force
        $proc.WaitForExit()
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    while ((Get-Process -Id $lastPid -ErrorAction SilentlyContinue) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 200 }
    if (Get-Process -Id $lastPid -ErrorAction SilentlyContinue) { throw 'Root survived monitor shutdown' }
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    while ((Get-Process -Id $listenerPid -ErrorAction SilentlyContinue) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 200 }
    if (Get-Process -Id $listenerPid -ErrorAction SilentlyContinue) { throw 'Listener survived monitor shutdown' }
    Write-Host "Smoke test passed (service=$ServiceMode)"
} finally {
    if ($installed) {
        Stop-Service ProcessMonitor -ErrorAction SilentlyContinue
        & sc.exe delete ProcessMonitor | Out-Host
    }
    if ($proc -and !$proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue; $proc.WaitForExit() }
    Get-ChildItem -LiteralPath $dir -Filter '*.log' -ErrorAction SilentlyContinue | ForEach-Object { Write-Host $_.Name; Get-Content -LiteralPath $_.FullName -Tail 30 }
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
}
