#Requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
$service = Get-Service -Name ProcessMonitor -ErrorAction SilentlyContinue
if ($null -eq $service) { return }
if ($service.Status -ne 'Stopped') {
    Stop-Service -Name ProcessMonitor
    $service.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(30))
}
& sc.exe delete ProcessMonitor
if ($LASTEXITCODE -ne 0) { throw 'Could not delete service.' }
