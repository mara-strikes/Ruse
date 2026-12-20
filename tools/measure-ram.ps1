<#
.SYNOPSIS
    Measure RAM for one Ruse process tree on Windows (issue #20).

.DESCRIPTION
    Samples the Ruse shell process plus every descendant process, which is
    where the app-owned WebView2 processes (browser, renderer, GPU, utility,
    crashpad) live. Unrelated Edge or WebView2 instances are never counted,
    because membership is by process ancestry from the Ruse root only, never
    by process name alone.

    Each sample reports private working set and private bytes in MiB, for the
    whole tree and split into shell, WebView2 descendants, and any other
    descendants. The script takes -Runs samples (default 3) spaced
    -IntervalSeconds apart and appends one CSV row per sample plus a median row for complete samples to -OutCsv, so scenarios accumulate
    in a single file. If all samples are invalid it writes raw rows and fails.

    No chat contents, window titles, command lines, or file paths are read
    into the output. Process names, PIDs, counts, and memory numbers only.

    Private working set is WorkingSetPrivate and private bytes is
    PrivateBytes from Win32_PerfFormattedData_PerfProc_Process, the same
    counters behind Task Manager's "Working set (private)" column. Private
    bytes is close to, but not identical to, Task Manager's "Commit size",
    so do not mix numbers from the two sources in one table.

.PARAMETER Label
    Scenario name written to the CSV, for example "settled-empty",
    "500-turns-code", "streaming", "hidden-60s", "destroyed", "restored".
    Required, so rows can never land in the file unlabelled.

.PARAMETER RootPid
    PID of the Ruse shell process. Preferred when more than one candidate
    root is running. Find it in Task Manager's Details tab.

.PARAMETER ProcessName
    Candidate shell process names when -RootPid is not given. Defaults cover
    the renamed build (Ruse), the current product name (Muse), and the crate
    name (muse-wrapper). The script stops if more than one root matches.

.PARAMETER Runs
    Number of samples to take. Default 3, matching the median-of-three rule
    in issue #20.

.PARAMETER IntervalSeconds
    Seconds to wait between samples. Default 5.

.PARAMETER SettleSeconds
    Seconds to wait before the first sample, so the scenario can settle
    after you run the command. Default 0.

.PARAMETER OutCsv
    CSV file to append to. Created with a header if it does not exist.
    Default .\ram-baseline.csv in the current directory.

.PARAMETER DetailCsv
    Optional second CSV with one row per process per sample (PID, parent
    PID, name, role, both memory numbers). Use it to prove which processes
    were counted, and that no WebView2 process exists in native-only mode.

.PARAMETER BuildId
    Build identifier to stamp on every row, for example the git commit or
    the installer version. Record it, numbers without a build are useless.

.PARAMETER MachineLabel
    Free text machine label, for example "Victus". The real hostname is
    never written unless you put it here yourself.

.PARAMETER Mode
    "webview" for the current client, "native" or "native-replay" for the
    native transcript. Replay numbers must stay labelled as replay.

.EXAMPLE
    .\measure-ram.ps1 -Label settled-empty -BuildId 20c9427 -MachineLabel Victus

.EXAMPLE
    .\measure-ram.ps1 -Label streaming -Runs 3 -IntervalSeconds 2 -DetailCsv .\ram-detail.csv

.EXAMPLE
    .\measure-ram.ps1 -Label hidden-60s -SettleSeconds 60 -RootPid 12345
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string]$Label,

    [int]$RootPid = 0,

    [string[]]$ProcessName = @('Ruse', 'Muse', 'muse-wrapper'),

    [ValidateRange(1, 100)]
    [int]$Runs = 3,

    [ValidateRange(0, 3600)]
    [int]$IntervalSeconds = 5,

    [ValidateRange(0, 3600)]
    [int]$SettleSeconds = 0,

    [string]$OutCsv = '.\ram-baseline.csv',

    [string]$DetailCsv = '',

    [string]$BuildId = '',

    [string]$MachineLabel = '',

    [ValidateSet('webview', 'native', 'native-replay')]
    [string]$Mode = 'webview'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-Median {
    param([double[]]$Values)
    $sorted = @($Values | Sort-Object)
    $count = $sorted.Count
    if ($count -eq 0) { return 0.0 }
    $mid = [int][Math]::Floor($count / 2)
    if ($count % 2 -eq 1) { return [double]$sorted[$mid] }
    return ([double]$sorted[$mid - 1] + [double]$sorted[$mid]) / 2.0
}

function ConvertTo-MiB {
    param([double]$Bytes)
    return [Math]::Round($Bytes / 1MB, 1)
}

function Resolve-RootPid {
    if ($RootPid -gt 0) {
        $root = Get-CimInstance Win32_Process -Filter "ProcessId = $RootPid" -ErrorAction SilentlyContinue
        if (-not $root) {
            throw "No process with PID $RootPid. Check the PID in Task Manager and try again."
        }
        if ([string]$root.Name -ieq 'msedgewebview2.exe') {
            throw "PID $RootPid is a WebView2 child, not the shell. Pass the Ruse shell PID instead, or the tree will miss the shell and sibling processes."
        }
        return [int]$root.ProcessId
    }
    $candidates = @()
    foreach ($name in $ProcessName) {
        $candidates += @(Get-CimInstance Win32_Process -Filter "Name = '$name.exe'" -ErrorAction SilentlyContinue)
    }
    # A shell process is a root when its parent is not itself a candidate.
    # This keeps a same-named helper child from looking like a second app.
    $candidateIds = @($candidates | ForEach-Object { [int]$_.ProcessId })
    $roots = @($candidates | Where-Object { $candidateIds -notcontains [int]$_.ParentProcessId })
    if ($roots.Count -eq 0) {
        throw "No Ruse shell process found (looked for: $($ProcessName -join ', ')). Start the app first, or pass -RootPid."
    }
    if ($roots.Count -gt 1) {
        $listing = ($roots | ForEach-Object { "$($_.Name) PID $($_.ProcessId)" }) -join '; '
        throw "More than one candidate root found: $listing. Re-run with -RootPid for the one you mean. Measuring the wrong tree silently is worse than stopping."
    }
    return [int]$roots[0].ProcessId
}

function Get-ProcessTree {
    param([int]$Root)
    # One snapshot of every process: id, parent, name, creation time.
    # Command lines and paths are deliberately not selected.
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, CreationDate)
    $byId = @{}
    foreach ($proc in $all) { $byId[[int]$proc.ProcessId] = $proc }
    if (-not $byId.ContainsKey($Root)) {
        throw "Root PID $Root disappeared before sampling. Is the app still running?"
    }
    # Breadth-first walk down from the root. The creation-time check guards
    # against PID reuse: a real child cannot be older than its parent, so a
    # stale parent id pointing at a recycled PID is not followed.
    $tree = @{}
    $queue = New-Object System.Collections.Queue
    $queue.Enqueue($Root)
    while ($queue.Count -gt 0) {
        $id = [int]$queue.Dequeue()
        if ($tree.ContainsKey($id)) { continue }
        $tree[$id] = $byId[$id]
        foreach ($proc in $all) {
            if ([int]$proc.ParentProcessId -ne $id) { continue }
            $childId = [int]$proc.ProcessId
            if ($tree.ContainsKey($childId)) { continue }
            if ($proc.CreationDate -and $byId[$id].CreationDate -and
                $proc.CreationDate -lt $byId[$id].CreationDate) { continue }
            $queue.Enqueue($childId)
        }
    }
    return $tree
}

function Get-Sample {
    param([int]$Root)
    $tree = Get-ProcessTree -Root $Root
    $ids = @($tree.Keys | ForEach-Object { [int]$_ })
    $filter = ($ids | ForEach-Object { "IDProcess = $_" }) -join ' OR '
    $counters = @(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter $filter `
        -Property IDProcess, WorkingSetPrivate, PrivateBytes)
    $counterById = @{}
    foreach ($counter in $counters) { $counterById[[int]$counter.IDProcess] = $counter }

    $detail = @()
    $missing = 0
    $totals = @{
        TotalPws = 0.0; TotalPb = 0.0
        ShellPws = 0.0; ShellPb = 0.0
        WebViewPws = 0.0; WebViewPb = 0.0
        OtherPws = 0.0; OtherPb = 0.0
        WebViewCount = 0
    }
    foreach ($id in $ids) {
        $proc = $tree[$id]
        $name = [string]$proc.Name
        if ($id -eq $Root) { $role = 'shell' }
        elseif ($name -ieq 'msedgewebview2.exe') { $role = 'webview2' }
        else { $role = 'other' }
        if (-not $counterById.ContainsKey($id)) {
            # Exited between the tree walk and the counter read. Count it,
            # flag the sample, never guess its numbers.
            $missing++
            continue
        }
        $pws = [double]$counterById[$id].WorkingSetPrivate
        $pb = [double]$counterById[$id].PrivateBytes
        $totals.TotalPws += $pws
        $totals.TotalPb += $pb
        if ($role -eq 'shell') { $totals.ShellPws += $pws; $totals.ShellPb += $pb }
        elseif ($role -eq 'webview2') {
            $totals.WebViewPws += $pws; $totals.WebViewPb += $pb; $totals.WebViewCount++
        }
        else { $totals.OtherPws += $pws; $totals.OtherPb += $pb }
        $detail += [pscustomobject]@{
            pid                   = $id
            parent_pid            = [int]$proc.ParentProcessId
            process_name          = $name
            role                  = $role
            private_working_set_mib = ConvertTo-MiB $pws
            private_bytes_mib       = ConvertTo-MiB $pb
        }
    }
    return [pscustomobject]@{
        ProcessCount   = $ids.Count
        MissingCount   = $missing
        WebViewCount   = $totals.WebViewCount
        TotalPwsMiB    = ConvertTo-MiB $totals.TotalPws
        TotalPbMiB     = ConvertTo-MiB $totals.TotalPb
        ShellPwsMiB    = ConvertTo-MiB $totals.ShellPws
        ShellPbMiB     = ConvertTo-MiB $totals.ShellPb
        WebViewPwsMiB  = ConvertTo-MiB $totals.WebViewPws
        WebViewPbMiB   = ConvertTo-MiB $totals.WebViewPb
        OtherPwsMiB    = ConvertTo-MiB $totals.OtherPws
        OtherPbMiB     = ConvertTo-MiB $totals.OtherPb
        Detail         = $detail
    }
}

function Get-WebViewRuntimeVersion {
    param([int]$Root)
    # Version string only. The path itself is read in memory and never
    # written out. Empty when no WebView2 process is in the tree, which is
    # itself the native-mode proof issue #20 asks for.
    $tree = Get-ProcessTree -Root $Root
    foreach ($id in $tree.Keys) {
        if ([string]$tree[$id].Name -ieq 'msedgewebview2.exe') {
            $withPath = Get-CimInstance Win32_Process -Filter "ProcessId = $id" -Property ExecutablePath
            if ($withPath -and $withPath.ExecutablePath -and (Test-Path -LiteralPath $withPath.ExecutablePath)) {
                return [string](Get-Item -LiteralPath $withPath.ExecutablePath).VersionInfo.FileVersion
            }
            return 'unknown'
        }
    }
    return ''
}

$root = Resolve-RootPid
$osBuild = ''
try { $osBuild = [string](Get-CimInstance Win32_OperatingSystem -Property BuildNumber).BuildNumber } catch { $osBuild = '' }
$runtimeVersion = Get-WebViewRuntimeVersion -Root $root

Write-Host "Measuring PID $root, label '$Label', mode $Mode, $Runs sample(s)."
if ($runtimeVersion) { Write-Host "WebView2 runtime version in tree: $runtimeVersion" }
else { Write-Host "No WebView2 process in tree (expected in native mode, a red flag in webview mode)." }
if ($SettleSeconds -gt 0) {
    Write-Host "Settling for $SettleSeconds second(s) before the first sample..."
    Start-Sleep -Seconds $SettleSeconds
}

$samples = @()
for ($run = 1; $run -le $Runs; $run++) {
    if ($run -gt 1 -and $IntervalSeconds -gt 0) { Start-Sleep -Seconds $IntervalSeconds }
    $sample = Get-Sample -Root $root
    $samples += $sample
    Write-Host ("sample {0}/{1}: total {2} MiB private WS, {3} MiB private bytes, {4} processes ({5} WebView2, {6} missing)" -f `
        $run, $Runs, $sample.TotalPwsMiB, $sample.TotalPbMiB, $sample.ProcessCount, $sample.WebViewCount, $sample.MissingCount)
    if ($sample.MissingCount -gt 0) {
        Write-Warning "Sample $run missed $($sample.MissingCount) process(es) that exited mid-read. The row is flagged in the CSV; re-run the scenario if it keeps happening."
    }
    if ($sample.TotalPwsMiB -le 0) {
        Write-Warning "Sample $run read a total private working set of zero, which means the performance counters did not populate. Do not use this row; check that the app is running and try again."
    }
    if ($Mode -eq 'webview' -and $sample.WebViewCount -eq 0) {
        Write-Warning "Sample $run found no WebView2 process in webview mode. The window may be destroyed; if that is the scenario, label it that way."
    }
    if ($Mode -ne 'webview' -and $sample.WebViewCount -gt 0) {
        Write-Warning "Sample $run found $($sample.WebViewCount) WebView2 process(es) in $Mode mode. Native-only mode must start no WebView; this row proves otherwise, keep it and report it."
    }
}

$timestamp = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ssK')
$rows = @()
for ($i = 0; $i -lt $samples.Count; $i++) {
    $s = $samples[$i]
    $rows += [pscustomobject][ordered]@{
        timestamp                 = $timestamp
        label                     = $Label
        mode                      = $Mode
        run                       = $i + 1
        build_id                  = $BuildId
        machine_label             = $MachineLabel
        os_build                  = $osBuild
        webview2_runtime_version  = $runtimeVersion
        root_pid                  = $root
        process_count             = $s.ProcessCount
        webview2_process_count    = $s.WebViewCount
        missing_processes         = $s.MissingCount
        total_private_ws_mib      = $s.TotalPwsMiB
        total_private_bytes_mib   = $s.TotalPbMiB
        shell_private_ws_mib      = $s.ShellPwsMiB
        shell_private_bytes_mib   = $s.ShellPbMiB
        webview2_private_ws_mib   = $s.WebViewPwsMiB
        webview2_private_bytes_mib = $s.WebViewPbMiB
        other_private_ws_mib      = $s.OtherPwsMiB
        other_private_bytes_mib   = $s.OtherPbMiB
        peak_total_private_ws_mib = ''
        peak_total_private_bytes_mib = ''
    }
}

# Keep all raw rows for diagnosis. Missing-process or empty counter reads
# must not pull down the median or misstate the peak.
$validSamples = @($samples | Where-Object {
    $_.MissingCount -eq 0 -and $_.TotalPwsMiB -gt 0
})
$medianRow = $null
if ($validSamples.Count -gt 0) {
    $medianRow = [pscustomobject][ordered]@{
        timestamp                 = $timestamp
        label                     = $Label
        mode                      = $Mode
        run                       = 'median'
        build_id                  = $BuildId
        machine_label             = $MachineLabel
        os_build                  = $osBuild
        webview2_runtime_version  = $runtimeVersion
        root_pid                  = $root
        process_count             = Get-Median @($validSamples | ForEach-Object { [double]$_.ProcessCount })
        webview2_process_count    = Get-Median @($validSamples | ForEach-Object { [double]$_.WebViewCount })
        missing_processes         = ($validSamples | Measure-Object -Property MissingCount -Sum).Sum
        total_private_ws_mib      = Get-Median @($validSamples | ForEach-Object { $_.TotalPwsMiB })
        total_private_bytes_mib   = Get-Median @($validSamples | ForEach-Object { $_.TotalPbMiB })
        shell_private_ws_mib      = Get-Median @($validSamples | ForEach-Object { $_.ShellPwsMiB })
        shell_private_bytes_mib   = Get-Median @($validSamples | ForEach-Object { $_.ShellPbMiB })
        webview2_private_ws_mib   = Get-Median @($validSamples | ForEach-Object { $_.WebViewPwsMiB })
        webview2_private_bytes_mib = Get-Median @($validSamples | ForEach-Object { $_.WebViewPbMiB })
        other_private_ws_mib      = Get-Median @($validSamples | ForEach-Object { $_.OtherPwsMiB })
        other_private_bytes_mib   = Get-Median @($validSamples | ForEach-Object { $_.OtherPbMiB })
        peak_total_private_ws_mib = ($validSamples | Measure-Object -Property TotalPwsMiB -Maximum).Maximum
        peak_total_private_bytes_mib = ($validSamples | Measure-Object -Property TotalPbMiB -Maximum).Maximum
    }
    $rows += $medianRow
}

$rows | Export-Csv -LiteralPath $OutCsv -NoTypeInformation -Append -Encoding UTF8
Write-Host "Appended $($rows.Count) row(s) to $OutCsv"
if ($medianRow) {
    Write-Host ("median ({0}/{1} valid samples): total {2} MiB private WS, {3} MiB private bytes (shell {4} / WebView2 {5} MiB private WS), peak {6} MiB" -f `
        $validSamples.Count, $samples.Count, $medianRow.total_private_ws_mib, $medianRow.total_private_bytes_mib, `
        $medianRow.shell_private_ws_mib, $medianRow.webview2_private_ws_mib, $medianRow.peak_total_private_ws_mib)
}

if ($DetailCsv) {
    $detailRows = @()
    for ($i = 0; $i -lt $samples.Count; $i++) {
        foreach ($d in $samples[$i].Detail) {
            $detailRows += [pscustomobject][ordered]@{
                timestamp = $timestamp
                label     = $Label
                mode      = $Mode
                run       = $i + 1
                build_id  = $BuildId
                pid       = $d.pid
                parent_pid = $d.parent_pid
                process_name = $d.process_name
                role      = $d.role
                private_working_set_mib = $d.private_working_set_mib
                private_bytes_mib       = $d.private_bytes_mib
            }
        }
    }
    $detailRows | Export-Csv -LiteralPath $DetailCsv -NoTypeInformation -Append -Encoding UTF8
    Write-Host "Appended $($detailRows.Count) detail row(s) to $DetailCsv"
}

if (-not $medianRow) {
    throw "No complete RAM samples. Raw rows were saved; rerun the scenario before reporting a baseline."
}
