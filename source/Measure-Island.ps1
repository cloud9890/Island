# Opt-in resource telemetry for the selected running Island process and its
# WebView2 descendants. No command lines, window titles or content are saved.
[CmdletBinding()]
param(
    [ValidateRange(0,2147483647)][int]$IslandProcessId = 0,
    [ValidateRange(1,10080)][int]$Minutes = 10,
    [ValidateRange(2,300)][int]$IntervalSeconds = 5
)
$ErrorActionPreference = 'Stop'
$instances = @(Get-Process -Name Island -ErrorAction SilentlyContinue |
    Where-Object { !$IslandProcessId -or $_.Id -eq $IslandProcessId })
if ($instances.Count -ne 1) {
    throw 'Select one running Island process using -IslandProcessId.'
}
$root = $instances[0]
$destination = Join-Path (Split-Path -Parent $PSScriptRoot) 'scratch'
New-Item -ItemType Directory -Force -Path $destination | Out-Null
$csv = Join-Path $destination ("Island-{0}-{1}.csv" -f $root.Id,(Get-Date -Format 'yyyyMMdd-HHmmssfff'))
$timer = [Diagnostics.Stopwatch]::StartNew()
$previous = @{}
$previousTime = 0.0
$recent = [Collections.Generic.Queue[double]]::new()
$baseline = [Collections.Generic.List[double]]::new()
$window = [Math]::Max(3,[int](60 / $IntervalSeconds))
Write-Host "Writing Island resource samples to $csv"
while (!$root.HasExited) {
    $pool = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -Property ProcessId,ParentProcessId)
    $tree = [Collections.Generic.HashSet[int]]::new()
    $null = $tree.Add($root.Id)
    do {
        $size = $tree.Count
        foreach ($child in $pool) {
            if ($tree.Contains($child.ParentProcessId)) {
                $null = $tree.Add($child.ProcessId)
            }
        }
    } while ($tree.Count -gt $size)
    $now = $timer.Elapsed.TotalSeconds
    $cpu = 0.0
    $privateBytes = 0L
    $resident = 0L
    $current = @{}
    $handles = 0
    foreach ($process in Get-Process -Id @($tree) -ErrorAction SilentlyContinue) {
        try {
            $id = '{0}-{1}' -f $process.Id, $process.StartTime.Ticks
            $seconds = $process.TotalProcessorTime.TotalSeconds
            if ($null -eq $seconds) { continue }
            if ($previous.ContainsKey($id)) {
                $cpu += [Math]::Max(0.0, $seconds - $previous[$id])
            }
            $current[$id] = $seconds
            $privateBytes += $process.PrivateMemorySize64
            $resident += $process.WorkingSet64
            $handles += $process.HandleCount
        } catch [System.InvalidOperationException] {
            # A renderer exited while its counters were being read.
            continue
        } finally {
            $process.Dispose()
        }
    }
    if ($root.HasExited -or !$current.Count) { break }
    $privateMiB = [Math]::Round($privateBytes / 1MB, 2)
    $change = $null
    if ($baseline.Count -lt $window) {
        $baseline.Add($privateMiB)
    } else {
        $recent.Enqueue($privateMiB)
        if ($recent.Count -gt $window) { $null = $recent.Dequeue() }
        if ($recent.Count -eq $window) {
            $change = [Math]::Round(($recent | Measure-Object -Average).Average -
                ($baseline | Measure-Object -Average).Average, 2)
        }
    }
    $cpuPercent = if ($previous.Count -gt 0 -and $now -gt $previousTime) {
        [Math]::Round(100 * $cpu / ($now - $previousTime) / [Environment]::ProcessorCount, 2)
    }
    [pscustomobject]@{
        Utc = [datetime]::UtcNow.ToString('o')
        ElapsedSeconds = [Math]::Round($now, 2)
        Processes = $current.Count
        CpuPercent = $cpuPercent
        PrivateMiB = $privateMiB
        PrivateChangeMiB = $change
        WorkingSetMiB = [Math]::Round($resident / 1MB, 2)
        Handles = $handles
    } | Export-Csv -LiteralPath $csv -Append -NoTypeInformation
    $previous = $current
    $previousTime = $now
    $remaining = $Minutes * 60 - $timer.Elapsed.TotalSeconds
    if ($remaining -le 0) { break }
    Start-Sleep -Seconds ([Math]::Min([double]$IntervalSeconds, $remaining))
}
$root.Dispose()
Write-Output $csv
