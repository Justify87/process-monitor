#Requires -RunAsAdministrator
param(
    [Parameter(Mandatory=$true)][string]$Executable,
    [Parameter(Mandatory=$true)][string]$Config,
    [Parameter(Mandatory=$true)][System.Management.Automation.PSCredential]$Credential,
    [switch]$Automatic
)
$ErrorActionPreference = 'Stop'
if (Get-Service -Name ProcessMonitor -ErrorAction SilentlyContinue) { throw 'ProcessMonitor already exists.' }
$exe = (Resolve-Path -LiteralPath $Executable).Path
$cfg = (Resolve-Path -LiteralPath $Config).Path
if (!(Test-Path -LiteralPath $exe -PathType Leaf) -or !(Test-Path -LiteralPath $cfg -PathType Leaf)) { throw 'Files required.' }
if ($exe.Contains('"') -or $cfg.Contains('"')) { throw 'Invalid path.' }
$command = '"{0}" service "{1}"' -f $exe,$cfg
$startup = if ($Automatic) { 'Automatic' } else { 'Manual' }
New-Service -Name ProcessMonitor -DisplayName 'Process Monitor' -BinaryPathName $command -Credential $Credential -StartupType $startup -Description 'Local Rust process supervisor' | Out-Null
Write-Host 'Installed but not started. Verify service-account permissions before Start-Service ProcessMonitor.'
