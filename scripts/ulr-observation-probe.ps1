# Temporary M03 native feasibility fixture, never an application backend.
# Query only owned/disposable fixture PIDs and metadata availability for PID 4.
# Do not emit foreign command lines, environment, SID or user paths.
param([int]$TargetPid = 0, [int]$ChildPid = 0, [string]$ExpectedPath = '', [switch]$KeepAlive)
$ErrorActionPreference = 'Stop'
$clock = [Diagnostics.Stopwatch]::StartNew()
$selfSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$wmiSelf = Get-WmiObject -Class Win32_Process -Filter "ProcessId=$PID"
if ($null -eq $wmiSelf) { throw 'WMI did not return its live caller' }
if ($TargetPid -eq 0) { $TargetPid = $PID; $ChildPid = $wmiSelf.ParentProcessId }
$result = @()
foreach ($id in @($TargetPid, $ChildPid) | Select-Object -Unique) {
    if ($id -eq 0) { continue }
    # Keep the actual process handle alive while comparing creation identity.
    $native = [Diagnostics.Process]::GetProcessById($id)
    try {
        $null = $native.Handle
        $creation = $native.StartTime.ToUniversalTime()
        $row = Get-WmiObject -Class Win32_Process -Filter "ProcessId=$id"
        if ($null -eq $row -or $native.HasExited) { throw 'Fixture process vanished during observation' }
        $owner = $row.GetOwnerSid()
        $deltaTicks = [Math]::Abs(($creation - $row.ConvertToDateTime($row.CreationDate).ToUniversalTime()).Ticks)
        $item = [ordered]@{
            pid = $id
            sameUser = ($owner.ReturnValue -eq 0 -and $owner.Sid -eq $selfSid)
            ownerAvailable = ($owner.ReturnValue -eq 0)
            creationDelta100ns = $deltaTicks
            sessionMatches = ([int]$row.SessionId -eq $native.SessionId)
            commandLineAvailable = -not [string]::IsNullOrWhiteSpace($row.CommandLine)
            imageAvailable = -not [string]::IsNullOrWhiteSpace($row.ExecutablePath)
            expectedPathPresent = ($ExpectedPath -eq '' -or ($null -ne $row.CommandLine -and $row.CommandLine.Contains($ExpectedPath)))
            imageMatches = $false
        }
        try {
            $item.imageMatches = [string]::Equals($native.MainModule.FileName, $row.ExecutablePath, [StringComparison]::OrdinalIgnoreCase)
        } catch { }
        $result += $item
    } finally { $native.Dispose() }
}
$foreign = Get-WmiObject -Class Win32_Process -Filter 'ProcessId=4'
$foreignResult = [ordered]@{
    present = ($null -ne $foreign)
    imageAvailable = ($null -ne $foreign -and -not [string]::IsNullOrWhiteSpace($foreign.ExecutablePath))
    commandLineAvailable = ($null -ne $foreign -and -not [string]::IsNullOrWhiteSpace($foreign.CommandLine))
}
$gone = Start-Process -FilePath "$env:SystemRoot\System32\PING.EXE" -ArgumentList '-n','3','127.0.0.1' -NoNewWindow -PassThru
try {
    $oldPid = $gone.Id
    $oldTime = $gone.StartTime.ToUniversalTime()
    $gone.WaitForExit()
    $old = Get-WmiObject -Class Win32_Process -Filter "ProcessId=$oldPid"
    $endedRejected = ($null -eq $old -or $old.ConvertToDateTime($old.CreationDate).ToUniversalTime() -ne $oldTime)
} finally { $gone.Dispose() }
$clock.Stop()
$moduleRoots = @($env:PSModulePath -split ';' | Where-Object { $_ } | ForEach-Object {
    [ordered]@{ exists = [IO.Directory]::Exists($_); inEngine = $_.StartsWith($PSHOME,[StringComparison]::OrdinalIgnoreCase);
        inProgramFiles = $_.StartsWith($env:ProgramFiles,[StringComparison]::OrdinalIgnoreCase) }
})
$report = [ordered]@{ rows = $result; foreign = $foreignResult; endedRejected = $endedRejected; elapsedMs = $clock.ElapsedMilliseconds; moduleRoots = $moduleRoots }
Write-Output ("ULR_WMI_EVIDENCE " + ($report | ConvertTo-Json -Compress -Depth 5))
if ($result.Count -eq 0 -or @($result | Where-Object { -not $_.sameUser -or -not $_.sessionMatches -or -not $_.commandLineAvailable -or -not $_.imageAvailable -or $_.creationDelta100ns -gt 10000000 }).Count -ne 0 -or -not $endedRejected) {
    throw 'WMI could not establish required live same-account fixture evidence'
}
if ($ExpectedPath -ne '' -and @($result | Where-Object { -not $_.expectedPathPresent }).Count -ne 0) {
    throw 'WMI did not expose the expected fixture script invocation'
}
Write-Output 'ULR_WMI_SELF_OK'
if ($KeepAlive) { Start-Sleep -Seconds 90 }
exit 0
