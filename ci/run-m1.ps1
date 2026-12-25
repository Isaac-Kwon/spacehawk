#requires -Version 5.1
<#
.SYNOPSIS
    Collects the evidence for milestone M1: the CLI prints a folder's largest items with
    correct allocated sizes.

.DESCRIPTION
    CI HARNESS ONLY. Product code never calls PowerShell (KICKOFF rule 11).

    Steps:
      1. hawk scan of a fixture folder with known files (largest children, largest files)
      2. hawk check-sizes of the fixture
      3. hawk check-sizes of C:\Windows\System32 and of Program Files (real data)
      4. a timed hawk scan of C:\, stopped after -ScanSeconds (10 minutes by default)
      5. hawk bench synthetic with 2,000,000 files

    Every step runs even when an earlier one failed. Reports (*.txt), output logs (*.log)
    and summary.md are written to the output folder. The exit code is 1 if step 1, 2 or 5
    failed (non-zero exit code or missing output). Steps 3 and 4 are informational: a
    failure there is a warning only.

    The fixture is created in a new folder under the user profile and removed at the end.
    hawk only reads. Note that steps 3 and 4 read the metadata of the whole C: volume, so
    ask the owner before running this on their machine.

.EXAMPLE
    .\ci\run-m1.ps1 -BinDir target\release -OutDir m1-out
#>
[CmdletBinding()]
param(
    [string]$BinDir = 'target\release',
    [string]$OutDir = 'm1-out',
    # The walk of C:\ on a hosted runner can take a quarter of an hour. It is informational,
    # so it must not hold up the job; a longer limit is a choice of whoever starts the script.
    [ValidateRange(1, 3600)]
    [int]$ScanSeconds = 600
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# hawk writes UTF-8; without this the Korean file name is garbled in the CI log.
try {
    [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
}
catch {
    Write-Host "note: the console encoding could not be set: $($_.Exception.Message)"
}

$onCi = $env:GITHUB_ACTIONS -eq 'true'
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object System.Security.Principal.WindowsPrincipal($identity)
$elevated = $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)

$results = New-Object System.Collections.ArrayList
$notes = New-Object System.Collections.ArrayList

function Add-Note([string]$Text) {
    Write-Host "note: $Text"
    [void]$script:notes.Add($Text)
}

# Quotes one argument for a Windows command line. Start-Process in Windows PowerShell
# joins its argument list with spaces and adds no quotes of its own.
function ConvertTo-Argument([string]$Value) {
    if ($Value -notmatch '[\s"]' -and $Value.Length -gt 0) { return $Value }
    # Backslashes are literal unless they precede a quote, where they must be doubled.
    $escaped = $Value -replace '(\\*)"', '$1$1\"'
    $escaped = $escaped -replace '(\\+)$', '$1$1'
    return '"' + $escaped + '"'
}

function Format-ExitCode($Code) {
    if ($null -eq $Code) { return 'unknown' }
    # Crash codes such as access violations are only recognizable in hexadecimal.
    if ($Code -lt 0 -or $Code -gt 255) { return ('{0} (0x{0:X8})' -f $Code) }
    return "$Code"
}

function Read-Lines([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    Get-Content -LiteralPath $Path -Encoding UTF8
}

# Runs hawk once and records what happened. -Report adds --report <OutDir>\<Name>.txt.
# -Required makes a failure of this step fail the script. -KeyPattern selects the output
# lines shown in the summary table.
function Invoke-Step {
    param(
        [string]$Name,
        [string[]]$Arguments,
        [int]$TimeoutSeconds,
        [string]$KeyPattern,
        [switch]$Report,
        [switch]$Required
    )

    if ($script:onCi) { Write-Host "::group::$Name" }
    Write-Host "==> $Name"
    $reportPath = Join-Path $script:OutDir "$Name.txt"
    $stdoutPath = Join-Path $script:OutDir "$Name.stdout.log"
    $stderrPath = Join-Path $script:OutDir "$Name.stderr.log"
    $exitCode = $null
    $problem = ''
    $resultLine = ''
    $facts = ''
    $seconds = 0.0
    $process = $null
    $watch = New-Object System.Diagnostics.Stopwatch
    try {
        # Files left over from an earlier local run must not count.
        foreach ($path in $reportPath, $stdoutPath, $stderrPath) {
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }
        }
        $all = $Arguments
        if ($Report) { $all = $Arguments + @('--report', $reportPath) }
        $line = @($all | ForEach-Object { ConvertTo-Argument $_ }) -join ' '
        Write-Host "hawk $line"

        $watch.Start()
        $process = Start-Process -FilePath (Join-Path $script:BinDir 'hawk.exe') -ArgumentList $line `
            -NoNewWindow -PassThru -RedirectStandardOutput $stdoutPath -RedirectStandardError $stderrPath
        # Without touching Handle now, ExitCode stays empty after the process has ended.
        try {
            $null = $process.Handle
        }
        catch {
            Add-Note "${Name}: the process ended before its handle was opened, the exit code may be unknown"
        }
        if ($process.WaitForExit($TimeoutSeconds * 1000)) {
            $process.WaitForExit()
            $exitCode = $process.ExitCode
        }
        else {
            $problem = "timeout after $TimeoutSeconds s"
        }
    }
    catch {
        $problem = "harness error: $($_.Exception.Message)"
    }
    finally {
        $watch.Stop()
        $seconds = [Math]::Round($watch.Elapsed.TotalSeconds, 1)
        if ($null -ne $process) {
            try {
                if (-not $process.HasExited) { $process.Kill() }
                [void]$process.WaitForExit(10000)
            }
            catch {
                Add-Note "${Name}: could not stop the process: $($_.Exception.Message)"
            }
        }
    }

    try {
        $output = @(Read-Lines $stdoutPath)
        if ($Report -and (Test-Path -LiteralPath $reportPath)) { $output = @(Read-Lines $reportPath) }
        $resultLines = @($output | Where-Object { $_ -cmatch '^RESULT:' })
        if ($resultLines.Count -gt 0) { $resultLine = $resultLines[$resultLines.Count - 1] }
        $facts = @($output | Where-Object { $_ -match $KeyPattern } | Select-Object -First 14) -join '; '

        if ($problem -eq '') {
            if ($exitCode -ne 0) {
                $problem = "exit code $(Format-ExitCode $exitCode)"
            }
            elseif (@(Read-Lines $stdoutPath).Count -eq 0) {
                $problem = 'no output on stdout'
            }
            elseif ($Report -and -not (Test-Path -LiteralPath $reportPath)) {
                $problem = 'no report file'
            }
            elseif ($resultLine -cmatch '^RESULT: FAIL') {
                $problem = 'report says FAIL'
            }
        }

        Write-Host "---- $Name output ----"
        $output | Select-Object -First 200 | ForEach-Object { Write-Host $_ }
        if (@(Read-Lines $stderrPath).Count -gt 0) {
            Write-Host "---- $Name stderr (last 60 lines) ----"
            Get-Content -LiteralPath $stderrPath -Tail 60 -Encoding UTF8 | ForEach-Object { Write-Host $_ }
        }
    }
    catch {
        if ($problem -eq '') { $problem = "harness error: $($_.Exception.Message)" }
    }

    $status = 'OK'
    if ($problem -ne '') {
        $status = 'WARN'
        if ($Required) { $status = 'FAIL' }
    }
    [void]$script:results.Add([pscustomobject]@{
            Name     = $Name
            Status   = $status
            ExitCode = (Format-ExitCode $exitCode)
            Seconds  = $seconds
            Result   = $resultLine
            Problem  = $problem
            Facts    = $facts
        })

    Write-Host "==> ${Name}: $status in $seconds s $problem"
    if ($script:onCi) {
        Write-Host '::endgroup::'
        # Outside the group, so that failures are visible without unfolding anything.
        if ($status -eq 'FAIL') { Write-Host "::error::m1 ${Name}: $problem $resultLine" }
        if ($status -eq 'WARN') { Write-Host "::warning::m1 ${Name}: $problem $resultLine" }
    }
}

# A file of the given size with non-zero content.
function New-FixtureFile([string]$Path, [int]$Size) {
    $bytes = New-Object byte[] $Size
    (New-Object System.Random($Size)).NextBytes($bytes)
    [System.IO.File]::WriteAllBytes($Path, $bytes)
}

# The script stays pure ASCII: Windows PowerShell 5.1 reads a file without a byte order
# mark in the ANSI code page. These are the Hangul syllables of "hangeul".
$koreanName = -join [char[]]@(0xD55C, 0xAE00)

# ---- Steps --------------------------------------------------------------------------

$fixture = Join-Path $env:USERPROFILE ('spacehawk-m1-' + [Guid]::NewGuid().ToString('N'))
$fixtureCreated = $false
try {
    try {
        [void][System.IO.Directory]::CreateDirectory($fixture)
        $fixtureCreated = $true
        New-FixtureFile (Join-Path $fixture 'size-0.bin') 0
        New-FixtureFile (Join-Path $fixture 'size-1.bin') 1
        New-FixtureFile (Join-Path $fixture 'size-100.bin') 100
        New-FixtureFile (Join-Path $fixture 'size-5000.bin') 5000
        New-FixtureFile (Join-Path $fixture 'size-100000.bin') 100000
        New-FixtureFile (Join-Path $fixture 'size-3MiB.bin') (3 * 1024 * 1024)
        $sub = Join-Path $fixture 'sub'
        $deep = Join-Path $sub 'deeper\deepest'
        [void][System.IO.Directory]::CreateDirectory($deep)
        [void][System.IO.Directory]::CreateDirectory((Join-Path $fixture 'empty-folder'))
        New-FixtureFile (Join-Path $sub 'inner-70000.bin') 70000
        New-FixtureFile (Join-Path $sub 'deeper\middle-200000.bin') 200000
        New-FixtureFile (Join-Path $deep 'leaf-10.bin') 10
        New-FixtureFile (Join-Path $fixture "$koreanName.txt") 12345
    }
    catch {
        Add-Note "Creating the fixture failed: $($_.Exception.Message)"
        [void]$results.Add([pscustomobject]@{
                Name = 'fixture'; Status = 'FAIL'; ExitCode = '-'; Seconds = 0; Result = ''
                Problem = $_.Exception.Message; Facts = ''
            })
    }

    # The summary table shows at most 14 lines per step, so only these keys are picked.
    $scanKeys = '^(file_system|cluster_size|allocated_human|logical_human|files|folders|links|online_only|entry_errors|elapsed_seconds|files_per_second|skipped_folders|notice):'
    $sizeKeys = '^(files_compared|query_failures|exact_matches|mismatches_resident_band|mismatches_other|estimated_total_bytes|measured_total_bytes|error_percent|cluster_size|cluster_source):'

    Invoke-Step -Name 'scan-fixture' -Arguments @('scan', $fixture, '--top', '20') `
        -TimeoutSeconds 300 -KeyPattern $scanKeys -Report -Required
    Invoke-Step -Name 'scan-fixture-files' -Arguments @('scan', $fixture, '--files', '--top', '20') `
        -TimeoutSeconds 300 -KeyPattern $scanKeys -Required
    $listed = @(Read-Lines (Join-Path $OutDir 'scan-fixture-files.stdout.log') |
        Where-Object { $_.Contains($koreanName) }).Count -gt 0
    Add-Note "Korean file name listed by 'hawk scan --files': $listed"

    Invoke-Step -Name 'check-sizes-fixture' -Arguments @('check-sizes', $fixture) `
        -TimeoutSeconds 300 -KeyPattern $sizeKeys -Report -Required

    Invoke-Step -Name 'check-sizes-system32' `
        -Arguments @('check-sizes', (Join-Path $env:SystemRoot 'System32'), '--sample', '3000') `
        -TimeoutSeconds 180 -KeyPattern $sizeKeys -Report
    Invoke-Step -Name 'check-sizes-program-files' `
        -Arguments @('check-sizes', $env:ProgramFiles, '--sample', '3000') `
        -TimeoutSeconds 180 -KeyPattern $sizeKeys -Report

    Invoke-Step -Name 'scan-c' -Arguments @('scan', 'C:\', '--mft', '--top', '30') `
        -TimeoutSeconds $ScanSeconds -KeyPattern $scanKeys -Report

    # Runs both scanners, so it also times the walk of the whole volume.
    Invoke-Step -Name 'compare-c' -Arguments @('compare', 'C:', '--top', '40') `
        -TimeoutSeconds $ScanSeconds -KeyPattern '^(walk|mft|total|difference|unexplained)[a-z_]*:' -Report
    Invoke-Step -Name 'reconcile-c' -Arguments @('reconcile', 'C:') `
        -TimeoutSeconds 180 -KeyPattern '^[a-z_]+: ' -Report
    Invoke-Step -Name 'bench-treemap' -Arguments @('bench', 'treemap', '--files', '2000000') `
        -TimeoutSeconds 300 -KeyPattern '^[A-Za-z][A-Za-z0-9_ /()-]*: ' -Required

    Invoke-Step -Name 'bench-synthetic' -Arguments @('bench', 'synthetic', '--files', '2000000') `
        -TimeoutSeconds 300 -KeyPattern '^[A-Za-z][A-Za-z0-9_ /()-]*: ' -Required
}
finally {
    # Only the folder this run created is removed.
    if ($fixtureCreated) {
        try {
            [System.IO.Directory]::Delete($fixture, $true)
        }
        catch {
            Add-Note "The fixture $fixture could not be removed: $($_.Exception.Message)"
        }
    }
}

# ---- Summary ------------------------------------------------------------------------

function ConvertTo-Cell([string]$Text) {
    $flat = ($Text -replace '[\r\n]+', ' ').Replace('|', '\|').Replace('<', '&lt;')
    if ($flat.Length -gt 600) { $flat = $flat.Substring(0, 600) + '...' }
    return $flat
}

$summary = New-Object System.Text.StringBuilder
[void]$summary.AppendLine('## M1 scan checks')
[void]$summary.AppendLine()
[void]$summary.AppendLine("- Elevated session: $elevated")
foreach ($note in $notes) { [void]$summary.AppendLine("- Note: $note") }
[void]$summary.AppendLine()
[void]$summary.AppendLine('`WARN` marks a failed informational step; it does not fail the job.')
[void]$summary.AppendLine()
[void]$summary.AppendLine('| Step | Status | Exit code | Seconds | RESULT or problem | Key numbers |')
[void]$summary.AppendLine('|---|---|---|---|---|---|')
foreach ($result in $results) {
    $outcome = (@($result.Problem, $result.Result) | Where-Object { $_ -ne '' }) -join '; '
    [void]$summary.AppendLine("| $($result.Name) | $($result.Status) | $($result.ExitCode) | $($result.Seconds) | $(ConvertTo-Cell $outcome) | $(ConvertTo-Cell $result.Facts) |")
}
foreach ($result in $results) {
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('<details>')
    [void]$summary.AppendLine("<summary>$($result.Name): $($result.Status)</summary>")
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('````text')
    $lines = @(Read-Lines (Join-Path $OutDir "$($result.Name).stdout.log") | Select-Object -First 120)
    if ($lines.Count -eq 0) { $lines = @('(no output)') }
    foreach ($line in $lines) { [void]$summary.AppendLine($line) }
    if ($result.Status -ne 'OK') {
        $errorLog = Join-Path $OutDir "$($result.Name).stderr.log"
        if (Test-Path -LiteralPath $errorLog) {
            [void]$summary.AppendLine('---- stderr (last 30 lines) ----')
            foreach ($line in @(Get-Content -LiteralPath $errorLog -Tail 30 -Encoding UTF8)) {
                [void]$summary.AppendLine($line)
            }
        }
    }
    [void]$summary.AppendLine('````')
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('</details>')
}

$summaryPath = Join-Path $OutDir 'summary.md'
# UTF-8 without a byte order mark: the file is appended to the job summary as it is.
[System.IO.File]::WriteAllText($summaryPath, $summary.ToString(), (New-Object System.Text.UTF8Encoding($false)))

Write-Host ''
foreach ($result in $results) {
    Write-Host ('{0,-28} {1,-5} {2,8} s  {3} {4}' -f $result.Name, $result.Status, $result.Seconds, $result.Problem, $result.Result)
}
Write-Host "Summary written to $summaryPath"

$failed = @($results | Where-Object { $_.Status -eq 'FAIL' })
if ($failed.Count -gt 0) {
    Write-Host "$($failed.Count) required step(s) FAILED"
    exit 1
}
exit 0
