<#
Samples existing processes; does not start, stop, elevate or configure them.
Run each scenario for >=180 seconds after 30 seconds of warm-up.
CPU machine percent = process CPU delta / wall delta / logical processors *100.
CPU one-core percent is also reported to make multicore normalization explicit.
The script's own overhead is not included in the monitored process CPU time.
#>
[CmdletBinding()]
param(
    [string[]]$ProcessNames = @('traffic-monitor-rs'),
    [ValidateRange(10, 86400)][int]$Seconds = 180,
    [ValidateRange(250, 60000)][int]$IntervalMs = 1000,
    [string]$OutputCsv = (Join-Path $PWD 'process-measurements.csv')
)
$ErrorActionPreference = 'Stop'
$logical = [Environment]::ProcessorCount
$watch = [System.Diagnostics.Stopwatch]::StartNew()
$previous = @{}
$rows = [System.Collections.Generic.List[object]]::new()
$targets = @(foreach ($name in $ProcessNames) {
    Get-Process -Name $name -ErrorAction Stop
})
if ($targets.Count -eq 0) { throw 'No matching process is running.' }
Write-Host "Monitoring $($targets.Count) process(es) for $Seconds seconds; logical CPUs=$logical"
foreach ($target in $targets) {
    $target.Refresh()
    $previous[$target.Id] = @{ Time = $watch.Elapsed.TotalSeconds; Cpu = $target.TotalProcessorTime.TotalSeconds }
}
while ($watch.Elapsed.TotalSeconds -lt $Seconds) {
    Start-Sleep -Milliseconds $IntervalMs
    foreach ($target in $targets) {
        try {
            $target.Refresh()
            if ($target.HasExited) { continue }
            $now = $watch.Elapsed.TotalSeconds
            $cpu = $target.TotalProcessorTime.TotalSeconds
            $last = $previous[$target.Id]
            $wall = $now - $last.Time
            if ($wall -le 0) { continue }
            $oneCore = [Math]::Max(0, (($cpu - $last.Cpu) / $wall) * 100)
            $rows.Add([pscustomobject]@{
                Timestamp = [DateTimeOffset]::Now.ToString('o')
                Process = $target.ProcessName
                Pid = $target.Id
                ElapsedSeconds = [Math]::Round($now, 3)
                IntervalSeconds = [Math]::Round($wall, 6)
                CpuDeltaSeconds = [Math]::Round([Math]::Max(0, $cpu - $last.Cpu), 6)
                CpuMachinePercent = [Math]::Round($oneCore / $logical, 5)
                CpuOneCorePercent = [Math]::Round($oneCore, 5)
                WorkingSetMiB = [Math]::Round($target.WorkingSet64 / 1MB, 3)
                PrivateBytesMiB = [Math]::Round($target.PrivateMemorySize64 / 1MB, 3)
                Threads = $target.Threads.Count
                Handles = $target.HandleCount
                LogicalProcessors = $logical
            })
            $previous[$target.Id] = @{Time=$now; Cpu=$cpu}
        } catch {
            Write-Warning "Stopped reading PID $($target.Id): $($_.Exception.Message)"
        }
    }
}
if ($rows.Count -eq 0) { throw 'No samples were recorded.' }
$rows | Export-Csv -LiteralPath $OutputCsv -NoTypeInformation -Encoding UTF8
foreach ($group in ($rows | Group-Object Pid)) {
    $samples = $group.Group
    $wall = ($samples | Measure-Object IntervalSeconds -Sum).Sum
    $cpu = ($samples | Measure-Object CpuDeltaSeconds -Sum).Sum
    [pscustomobject]@{
        Process = $samples[0].Process
        Pid = $samples[0].Pid
        Samples = $samples.Count
        CpuMachineMeanPercent = [Math]::Round(100 * $cpu / $wall / $logical, 5)
        CpuOneCoreMeanPercent = [Math]::Round(100 * $cpu / $wall, 5)
        PrivateBytesMeanMiB = [Math]::Round(($samples | Measure-Object PrivateBytesMiB -Average).Average, 3)
        PrivateBytesMaxMiB = ($samples | Measure-Object PrivateBytesMiB -Maximum).Maximum
        WorkingSetMeanMiB = [Math]::Round(($samples | Measure-Object WorkingSetMiB -Average).Average, 3)
        HandlesMax = ($samples | Measure-Object Handles -Maximum).Maximum
    } | Format-List
}
Write-Host "Saved: $OutputCsv"
