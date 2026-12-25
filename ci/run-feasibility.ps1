#requires -Version 5.1
<#
.SYNOPSIS
    Runs the M0 feasibility checks (KICKOFF section 11) and collects the evidence.

.DESCRIPTION
    CI HARNESS ONLY. Product code never calls PowerShell (KICKOFF rule 11).

    Every check runs even when an earlier one failed. Reports (*.txt), output logs
    (*.log), screenshots (*.png) and summary.md are written to the output folder. The
    exit code is 1 if any check FAILED, otherwise 0. A SKIP is not a failure, except
    for the boot-sector check on CI (the runner is elevated, so it must be able to run).

    The Recycle Bin check runs in several folders. In the application data folders it is
    a probe: there Windows may delete permanently instead of recycling (docs/feasibility.md,
    section 4). A probe that finds a permanent deletion is reported as HAZARD, which is
    listed in the summary and does not fail the run. Any other failure of a probe is FAIL.

    Administrator rights are not required to start this script: without them the
    boot-sector check reports SKIP by itself.

    Note that the GUI checks move the mouse cursor, inject mouse input and take screenshots
    of the primary screen. Keep that in mind when running it on your own machine.

.EXAMPLE
    .\ci\run-feasibility.ps1 -BinDir target\release -OutDir feasibility-out -Drive C:
#>
[CmdletBinding()]
param(
    [string]$BinDir = 'target\release',
    [string]$OutDir = 'feasibility-out',
    [string]$Drive = 'C:'
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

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

$desktopAvailable = $false
try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $desktopAvailable = $true
}
catch {
    Add-Note "System.Windows.Forms could not be loaded, no screenshots or cursor movement: $($_.Exception.Message)"
}

function Save-Screenshot([string]$Path) {
    if (-not $script:desktopAvailable) { return }
    try {
        $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $bitmap = New-Object System.Drawing.Bitmap($bounds.Width, $bounds.Height)
        try {
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
            }
            finally {
                $graphics.Dispose()
            }
            $bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
        }
        finally {
            $bitmap.Dispose()
        }
    }
    catch {
        Add-Note "Screenshot $(Split-Path -Leaf $Path) failed: $($_.Exception.Message)"
    }
}

# Parks the cursor in the bottom right corner. A window that opens under a resting cursor
# can receive pointer events by itself; the bitmap check would then finish before the
# sweep and before the screenshot, and would prove nothing about real movement.
function Move-CursorAway {
    if (-not $script:desktopAvailable) { return }
    try {
        $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        [System.Windows.Forms.Cursor]::Position =
            New-Object System.Drawing.Point(($bounds.Right - 1), ($bounds.Bottom - 1))
    }
    catch {
        Add-Note "Moving the cursor failed: $($_.Exception.Message)"
    }
}

# Real mouse input for the pointer check.
#
# Placing the cursor with Cursor.Position alone is not enough: in the first CI run the
# 4K bitmap window was on screen under the moving cursor and WinUI still reported zero
# pointer events, because no input event is generated when no mouse device moved.
#
# Windows.UI.Input.Preview.Injection.InputInjector is the documented WinRT class for
# injecting input. It is used here through PowerShell's built-in WinRT projection: a safe
# WinRT call, with no P/Invoke signature and no compiled source in this repository.
$mouseInjector = $null
$mouseInfoType = $null
$mouseMoveOption = $null
if ($desktopAvailable) {
    try {
        $injectorType = [Windows.UI.Input.Preview.Injection.InputInjector, Windows.UI.Input.Preview.Injection, ContentType = WindowsRuntime]
        $mouseInfoType = [Windows.UI.Input.Preview.Injection.InjectedInputMouseInfo, Windows.UI.Input.Preview.Injection, ContentType = WindowsRuntime]
        $mouseOptionsType = [Windows.UI.Input.Preview.Injection.InjectedInputMouseOptions, Windows.UI.Input.Preview.Injection, ContentType = WindowsRuntime]
        $mouseMoveOption = [Enum]::Parse($mouseOptionsType, 'Move')
        $mouseInjector = $injectorType::TryCreate()
        if ($null -eq $mouseInjector) {
            Add-Note 'InputInjector.TryCreate returned nothing: no mouse input can be injected, pointer checks will fail'
        }
        else {
            Add-Note 'Mouse input is injected with the WinRT InputInjector'
        }
    }
    catch {
        $mouseInjector = $null
        Add-Note "WinRT InputInjector is not available, pointer checks will fail: $($_.Exception.Message)"
    }
}
$mouseInjectionFailed = $false

# Injects one relative mouse move. Failures are noted once and then ignored.
function Send-MouseMove([int]$DeltaX, [int]$DeltaY) {
    if ($null -eq $script:mouseInjector -or $script:mouseInjectionFailed) { return }
    try {
        $info = [Activator]::CreateInstance($script:mouseInfoType)
        $info.MouseOptions = $script:mouseMoveOption
        $info.DeltaX = $DeltaX
        $info.DeltaY = $DeltaY
        $listType = [System.Collections.Generic.List`1].MakeGenericType($script:mouseInfoType)
        $list = [Activator]::CreateInstance($listType)
        $list.Add($info)
        $script:mouseInjector.InjectMouseInput($list)
    }
    catch {
        $script:mouseInjectionFailed = $true
        Add-Note "Injecting mouse input failed: $($_.Exception.Message)"
    }
}

# Moves the cursor in small steps over the whole primary screen, pass after pass, until
# the time is up or the process exits. At every point the cursor is placed with the
# managed Cursor API and then nudged with injected input, which is what produces the
# pointer events.
function Invoke-CursorSweep([System.Diagnostics.Process]$Process, [double]$Seconds) {
    if (-not $script:desktopAvailable) { return }
    try {
        $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $watch = [System.Diagnostics.Stopwatch]::StartNew()
        $offset = 0
        :sweep while ($true) {
            for ($y = $bounds.Top + 20 + $offset; $y -lt $bounds.Bottom; $y += 40) {
                for ($x = $bounds.Left + 20 + $offset; $x -lt $bounds.Right; $x += 40) {
                    if ($Process.HasExited -or $watch.Elapsed.TotalSeconds -ge $Seconds) { break sweep }
                    [System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point($x, $y)
                    Send-MouseMove 3 2
                    Send-MouseMove -3 -2
                    Start-Sleep -Milliseconds 10
                }
            }
            # Shift the grid so that the next pass visits other points.
            $offset = ($offset + 7) % 40
        }
    }
    catch {
        Add-Note "Moving the cursor failed: $($_.Exception.Message)"
    }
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

function Start-Logged([string]$Name, [string]$Exe, [string[]]$Arguments) {
    $parameters = @{
        FilePath               = $Exe
        NoNewWindow            = $true
        PassThru               = $true
        RedirectStandardOutput = (Join-Path $script:OutDir "$Name.stdout.log")
        RedirectStandardError  = (Join-Path $script:OutDir "$Name.stderr.log")
    }
    if ($Arguments.Count -gt 0) {
        $parameters.ArgumentList = (@($Arguments | ForEach-Object { ConvertTo-Argument $_ }) -join ' ')
    }
    $process = Start-Process @parameters
    # Without touching Handle now, ExitCode stays empty after the process has ended.
    try {
        $null = $process.Handle
    }
    catch {
        # A very fast program can be gone already. That must not fail the check: the
        # report still decides it.
        Add-Note "${Name}: the process ended before its handle was opened, the exit code may be unknown"
    }
    return $process
}

function Stop-Hard([System.Diagnostics.Process]$Process) {
    try {
        if (-not $Process.HasExited) { $Process.Kill() }
        [void]$Process.WaitForExit(10000)
    }
    catch {
        Add-Note "Could not stop process $($Process.Id): $($_.Exception.Message)"
    }
}

function Format-ExitCode($Code) {
    if ($null -eq $Code) { return 'unknown' }
    # Crash codes such as access violations are only recognizable in hexadecimal.
    if ($Code -lt 0 -or $Code -gt 255) { return ('{0} (0x{0:X8})' -f $Code) }
    return "$Code"
}

function Read-ReportLines([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    Get-Content -LiteralPath $Path -Encoding UTF8
}

# Derives the status of a check from its report and exit code. $ExitCode is $null when
# it cannot be observed (the process started through runas).
function Get-Verdict([string]$ReportPath, $ExitCode) {
    $codeText = Format-ExitCode $ExitCode
    if ($ExitCode -eq 2) {
        return @{ Status = 'FAIL'; Reason = 'usage error (exit code 2)' }
    }
    if (-not (Test-Path -LiteralPath $ReportPath)) {
        return @{ Status = 'FAIL'; Reason = "no report file (exit code $codeText)" }
    }
    $lines = @(Read-ReportLines $ReportPath | Where-Object { $_ -cmatch '^RESULT:' })
    if ($lines.Count -eq 0) {
        return @{ Status = 'FAIL'; Reason = "report has no RESULT line (exit code $codeText)" }
    }
    $last = $lines[$lines.Count - 1]
    if ($last -cnotmatch '^RESULT: (PASS|FAIL|SKIP)(?:\s+(.*))?$') {
        return @{ Status = 'FAIL'; Reason = "unrecognized result line '$last' (exit code $codeText)" }
    }
    $status = $Matches[1]
    $reason = "$($Matches[2])".Trim()
    $expected = @{ PASS = 0; FAIL = 1; SKIP = 3 }[$status]
    if ($null -ne $ExitCode -and $ExitCode -ne $expected) {
        return @{ Status = 'FAIL'; Reason = "report says $status but the exit code is $codeText" }
    }
    return @{ Status = $status; Reason = $reason }
}

function Write-LogTail([string]$Name) {
    foreach ($stream in 'stdout', 'stderr') {
        $path = Join-Path $script:OutDir "$Name.$stream.log"
        if ((Test-Path -LiteralPath $path) -and (Get-Item -LiteralPath $path).Length -gt 0) {
            Write-Host "---- $Name $stream (last 60 lines) ----"
            Get-Content -LiteralPath $path -Tail 60 -Encoding UTF8 | ForEach-Object { Write-Host $_ }
        }
    }
}

function Complete-Check([string]$Name, [string]$Status, [string]$Reason) {
    [void]$script:results.Add([pscustomobject]@{ Name = $Name; Status = $Status; Reason = $Reason })
    $report = Join-Path $script:OutDir "$Name.txt"
    if (Test-Path -LiteralPath $report) {
        Write-Host "---- $Name report ----"
        Read-ReportLines $report | ForEach-Object { Write-Host $_ }
    }
    if ($Status -ne 'PASS') { Write-LogTail $Name }
    Write-Host "==> ${Name}: $Status $Reason"
    if ($script:onCi) {
        Write-Host '::endgroup::'
        # Outside the group, so that failures are visible without unfolding anything.
        if ($Status -eq 'FAIL') { Write-Host "::error::feasibility ${Name}: $Reason" }
        if ($Status -eq 'HAZARD') { Write-Host "::warning::feasibility ${Name}: $Reason" }
    }
}

function Start-CheckLog([string]$Name) {
    if ($script:onCi) { Write-Host "::group::$Name" }
    Write-Host "==> $Name"
    # A report left over from an earlier local run must not count.
    $report = Join-Path $script:OutDir "$Name.txt"
    if (Test-Path -LiteralPath $report) { Remove-Item -LiteralPath $report -Force }
}

# The reason `hawk feasibility recycle` gives when the file is gone and no Recycle Bin
# record exists for it.
$permanentDeletionReason = 'deleted but not found in the Recycle Bin'

# Turns the FAIL of a probe into HAZARD when it is the permanent deletion the probe is
# there to find. Everything else stays as it is.
function Resolve-ProbeVerdict([string]$Status, [string]$Reason) {
    if ($Status -eq 'FAIL' -and $Reason.StartsWith($script:permanentDeletionReason)) {
        return @{ Status = 'HAZARD'; Reason = "permanent deletion instead of the Recycle Bin: $Reason" }
    }
    return @{ Status = $Status; Reason = $Reason }
}

function Invoke-CliCheck([string]$Name, [string[]]$Arguments, [switch]$SkipIsFailure, [switch]$Probe) {
    Start-CheckLog $Name
    $status = 'FAIL'
    $reason = ''
    try {
        $report = Join-Path $script:OutDir "$Name.txt"
        $exe = Join-Path $script:BinDir 'hawk.exe'
        $process = Start-Logged $Name $exe ($Arguments + @('--report', $report))
        if ($process.WaitForExit(120000)) {
            $process.WaitForExit()
            $verdict = Get-Verdict $report $process.ExitCode
            $status = $verdict.Status
            $reason = $verdict.Reason
        }
        else {
            Stop-Hard $process
            $reason = 'harness timeout after 120 s'
        }
    }
    catch {
        $reason = "harness error: $($_.Exception.Message)"
    }
    if ($SkipIsFailure -and $status -eq 'SKIP') {
        $status = 'FAIL'
        $reason = "skipped although it must run here: $reason"
    }
    if ($Probe) {
        $resolved = Resolve-ProbeVerdict $status $reason
        $status = $resolved.Status
        $reason = $resolved.Reason
    }
    Complete-Check $Name $status $reason
}

# Runs the recycle check with standard rights. runas returns at once and hides the exit
# code, so only the report file tells what happened.
function Invoke-StandardRightsCheck([string]$Name, [string]$Dir, [switch]$Probe) {
    Start-CheckLog $Name
    $status = 'SKIP'
    $reason = 'could not start a standard-rights process on this runner'
    try {
        $report = Join-Path $script:OutDir "$Name.txt"
        $exe = Join-Path $script:BinDir 'hawk.exe'
        if (-not (Test-Path -LiteralPath $exe)) {
            $status = 'FAIL'
            $reason = "$exe does not exist"
        }
        else {
            $commandLine = '"' + $exe + '" feasibility recycle'
            if ($Dir) { $commandLine += ' --dir "' + $Dir + '"' }
            $commandLine += ' --report "' + $report + '"'
            # The whole command line is one argument of runas.
            $runas = Join-Path $env:SystemRoot 'System32\runas.exe'
            $process = Start-Logged $Name $runas @('/trustlevel:0x20000', $commandLine)
            if (-not $process.WaitForExit(30000)) {
                Stop-Hard $process
                Add-Note "${Name}: runas.exe did not return within 30 s"
            }
            $runasCode = $null
            if ($process.HasExited) { $runasCode = $process.ExitCode }

            $watch = [System.Diagnostics.Stopwatch]::StartNew()
            $finished = $false
            while (-not $finished -and $watch.Elapsed.TotalSeconds -lt 60) {
                try {
                    $finished = @(Read-ReportLines $report | Where-Object { $_ -cmatch '^RESULT:' }).Count -gt 0
                }
                catch {
                    # The other process may still hold the file open.
                    $finished = $false
                }
                if (-not $finished) {
                    # A failed runas starts nothing, so there is nothing to wait for.
                    if ($null -ne $runasCode -and $runasCode -ne 0) { break }
                    Start-Sleep -Milliseconds 500
                }
            }

            if (Test-Path -LiteralPath $report) {
                $verdict = Get-Verdict $report $null
                $status = $verdict.Status
                $reason = $verdict.Reason
            }
            else {
                # Exit code 0 means runas started something, which then left no report
                # (for example because the restricted token cannot write it).
                if ($runasCode -eq 0) { $reason = 'no report appeared from the standard-rights process' }
                $reason = "$reason (runas exit code $(Format-ExitCode $runasCode))"
            }
        }
    }
    catch {
        Add-Note "${Name}: $($_.Exception.Message)"
        $reason = "$reason ($($_.Exception.Message))"
    }
    if ($Probe) {
        $resolved = Resolve-ProbeVerdict $status $reason
        $status = $resolved.Status
        $reason = $resolved.Reason
    }
    Complete-Check $Name $status $reason
}

function Invoke-GuiCheck([string]$Name, [string]$Exe, [string[]]$Arguments, [int]$AutoExitMs) {
    Start-CheckLog $Name
    $status = 'FAIL'
    $reason = ''
    $process = $null
    try {
        $report = Join-Path $script:OutDir "$Name.txt"
        $commandArguments = @('--auto-exit-ms', "$AutoExitMs") + $Arguments + @('--report', $report)
        $limitMs = $AutoExitMs + 45000
        Move-CursorAway
        $watch = [System.Diagnostics.Stopwatch]::StartNew()
        $process = Start-Logged $Name (Join-Path $script:BinDir $Exe) $commandArguments

        # A check can pass and exit within a second or two. This screenshot is overwritten
        # while the process lives, so it shows the window as late as possible.
        while ($watch.ElapsedMilliseconds -lt 3500 -and -not $process.WaitForExit(750)) {
            Save-Screenshot (Join-Path $script:OutDir "$Name-early.png")
        }
        [void]$process.WaitForExit([int][Math]::Max(0, 4000 - $watch.ElapsedMilliseconds))
        Save-Screenshot (Join-Path $script:OutDir "$Name-1.png")
        Invoke-CursorSweep $process 12
        Save-Screenshot (Join-Path $script:OutDir "$Name-2.png")

        $remaining = [int][Math]::Max(0, $limitMs - $watch.ElapsedMilliseconds)
        if ($process.WaitForExit($remaining)) {
            $process.WaitForExit()
            $verdict = Get-Verdict $report $process.ExitCode
            $status = $verdict.Status
            $reason = $verdict.Reason
        }
        else {
            # Also covers a blocking message box, e.g. "install the Windows App Runtime".
            Save-Screenshot (Join-Path $script:OutDir "$Name-timeout.png")
            $reason = "harness timeout after $limitMs ms"
        }
    }
    catch {
        $reason = "harness error: $($_.Exception.Message)"
    }
    finally {
        if ($null -ne $process) { Stop-Hard $process }
    }
    Complete-Check $Name $status $reason
}

function Invoke-SmokeCheck([string]$Name, [string]$Exe) {
    Start-CheckLog $Name
    $status = 'FAIL'
    $reason = ''
    $process = $null
    try {
        $process = Start-Logged $Name (Join-Path $script:BinDir $Exe) @()
        $exited = $process.WaitForExit(8000)
        Save-Screenshot (Join-Path $script:OutDir "$Name.png")
        if ($exited) {
            $process.WaitForExit()
            $reason = "exited early with exit code $(Format-ExitCode $process.ExitCode)"
        }
        else {
            $process.Refresh()
            $title = $process.MainWindowTitle
            # windows-reactor's "install the runtime" message box is captioned with the
            # exe file name; the process is alive, but the application did not start.
            if ($title -eq $Exe) {
                $reason = "a message box titled '$title' is showing (Windows App Runtime missing?)"
            }
            else {
                $status = 'PASS'
                $reason = "still running after 8 s, main window title '$title'"
            }
        }
    }
    catch {
        $reason = "harness error: $($_.Exception.Message)"
    }
    finally {
        if ($null -ne $process) { Stop-Hard $process }
    }
    Complete-Check $Name $status $reason
}

# ---- Runner facts -------------------------------------------------------------------

$facts = New-Object System.Collections.ArrayList
$windowsVersion = "$([System.Environment]::OSVersion.Version)"
try {
    $current = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $windowsVersion = "$($current.ProductName), $($current.DisplayVersion), build $($current.CurrentBuild).$($current.UBR)"
}
catch {
    Add-Note "Could not read the Windows version from the registry: $($_.Exception.Message)"
}
[void]$facts.Add("Windows: $windowsVersion")
[void]$facts.Add("Elevated session: $elevated")

$resolution = 'unknown'
if ($desktopAvailable) {
    try {
        $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $resolution = "$($bounds.Width)x$($bounds.Height)"
    }
    catch {
        Add-Note "Could not query the screen: $($_.Exception.Message)"
    }
}
[void]$facts.Add("Primary screen: $resolution")

try {
    $packages = @(Get-AppxPackage -Name '*WindowsAppRuntime*' |
        ForEach-Object { $_.PackageFullName })
    if ($packages.Count -eq 0) { $packages = @('none') }
    [void]$facts.Add("WindowsAppRuntime packages: $($packages -join ', ')")
}
catch {
    [void]$facts.Add("WindowsAppRuntime packages: could not be listed ($($_.Exception.Message))")
}

# Recycle Bin settings of this account. With NukeOnDelete or NoRecycleFiles set, Windows
# deletes permanently, so a failing recycle check must be read together with these values.
try {
    $settings = New-Object System.Collections.ArrayList
    $bitBucket = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket'
    $keys = @()
    if (Test-Path -LiteralPath $bitBucket) {
        $keys = @(Get-Item -LiteralPath $bitBucket) + @(Get-ChildItem -LiteralPath $bitBucket -Recurse)
    }
    foreach ($key in $keys) {
        foreach ($name in 'NukeOnDelete', 'UseGlobalSettings') {
            $value = $key.GetValue($name)
            if ($null -ne $value) { [void]$settings.Add("$($key.PSChildName) $name=$value") }
        }
    }
    foreach ($hive in 'HKCU:', 'HKLM:') {
        $policy = "$hive\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"
        if (Test-Path -LiteralPath $policy) {
            $value = (Get-Item -LiteralPath $policy).GetValue('NoRecycleFiles')
            if ($null -ne $value) { [void]$settings.Add("$hive policy NoRecycleFiles=$value") }
        }
    }
    if ($settings.Count -eq 0) { [void]$settings.Add('no values set') }
    [void]$facts.Add("Recycle Bin settings: $($settings -join ', ')")
}
catch {
    [void]$facts.Add("Recycle Bin settings: could not be read ($($_.Exception.Message))")
}
$facts | ForEach-Object { Write-Host $_ }

# ---- Checks -------------------------------------------------------------------------

Invoke-CliCheck 'boot-sector' @('feasibility', 'boot-sector', $Drive) -SkipIsFailure:($onCi -or $elevated)
Invoke-CliCheck 'volume-props' @('feasibility', 'volume-props', $Drive)
Invoke-CliCheck 'alloc-size' @('feasibility', 'alloc-size')
# The Recycle Bin check, by location. These must pass: an ordinary folder of the user
# profile, with the rights of this session and with standard rights (SKIP where runas
# cannot start such a process), and the output folder, which on CI is on another volume
# with its own Recycle Bin.
Invoke-CliCheck 'recycle-profile' @('feasibility', 'recycle', '--dir', $env:USERPROFILE)
Invoke-StandardRightsCheck 'recycle-profile-standard' $env:USERPROFILE
Invoke-CliCheck 'recycle-outdir' @('feasibility', 'recycle', '--dir', $OutDir)
# Probes. In CI runs 51766080030 and 51766713697 a file in %TEMP% was deleted without any
# Recycle Bin record, for an elevated and for a standard-rights process, while the same
# call recycled a file in the profile folder. Microsoft documents that DeleteAsync with
# StorageDeleteOption.Default deletes permanently in "an application storage location".
# The probes record where that happens; the outcome is a finding, not a pass criterion.
Invoke-CliCheck 'recycle-temp' @('feasibility', 'recycle') -Probe
Invoke-StandardRightsCheck 'recycle-temp-standard' '' -Probe
Invoke-CliCheck 'recycle-localappdata' @('feasibility', 'recycle', '--dir', $env:LOCALAPPDATA) -Probe
Invoke-CliCheck 'recycle-roaming' @('feasibility', 'recycle', '--dir', $env:APPDATA) -Probe
Invoke-GuiCheck 'virtual-list' 'examples\feas_virtual_list.exe' @() 30000
Invoke-GuiCheck 'bitmap-4k' 'examples\feas_bitmap_4k.exe' @('--require-pointer') 30000
Invoke-SmokeCheck 'spacehawk-smoke' 'spacehawk.exe'

# ---- Summary ------------------------------------------------------------------------

function ConvertTo-Cell([string]$Text) {
    $flat = ($Text -replace '[\r\n]+', ' ').Replace('|', '\|').Replace('<', '&lt;')
    if ($flat.Length -gt 300) { $flat = $flat.Substring(0, 300) + '...' }
    return $flat
}

$summary = New-Object System.Text.StringBuilder
[void]$summary.AppendLine('## M0 feasibility checks')
[void]$summary.AppendLine()
if (-not $elevated) {
    [void]$summary.AppendLine('This session is not elevated: every check ran with standard rights.')
    [void]$summary.AppendLine()
}
foreach ($fact in $facts) { [void]$summary.AppendLine("- $fact") }
foreach ($note in $notes) { [void]$summary.AppendLine("- Note: $note") }
[void]$summary.AppendLine()
if (@($results | Where-Object { $_.Status -eq 'HAZARD' }).Count -gt 0) {
    [void]$summary.AppendLine('HAZARD: `DeleteAsync` deleted the test file permanently instead of moving it to the Recycle Bin. This is the finding of section 4 of docs/feasibility.md and does not fail the run.')
    [void]$summary.AppendLine()
}
[void]$summary.AppendLine('| Check | Status | Reason or key facts |')
[void]$summary.AppendLine('|---|---|---|')
foreach ($result in $results) {
    $detail = $result.Reason
    if ([string]::IsNullOrWhiteSpace($detail)) {
        $detail = @(Read-ReportLines (Join-Path $OutDir "$($result.Name).txt") |
            Where-Object { $_ -ne '' -and $_ -cnotmatch '^(check|RESULT):' }) -join '; '
    }
    [void]$summary.AppendLine("| $($result.Name) | $($result.Status) | $(ConvertTo-Cell $detail) |")
}
foreach ($result in $results) {
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('<details>')
    [void]$summary.AppendLine("<summary>$($result.Name): $($result.Status)</summary>")
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('````text')
    $reportLines = @(Read-ReportLines (Join-Path $OutDir "$($result.Name).txt"))
    if ($reportLines.Count -eq 0) { $reportLines = @('(no report)') }
    foreach ($line in $reportLines) { [void]$summary.AppendLine($line) }
    if ($result.Status -ne 'PASS') {
        $errorLog = Join-Path $OutDir "$($result.Name).stderr.log"
        if ((Test-Path -LiteralPath $errorLog) -and (Get-Item -LiteralPath $errorLog).Length -gt 0) {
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
    Write-Host ('{0,-26} {1,-6} {2}' -f $result.Name, $result.Status, $result.Reason)
}
Write-Host "Summary written to $summaryPath"

$hazards = @($results | Where-Object { $_.Status -eq 'HAZARD' })
if ($hazards.Count -gt 0) {
    Write-Host "$($hazards.Count) probe(s) found a permanent deletion (HAZARD, see docs/feasibility.md section 4)"
}
$failed = @($results | Where-Object { $_.Status -eq 'FAIL' })
if ($failed.Count -gt 0) {
    Write-Host "$($failed.Count) check(s) FAILED"
    exit 1
}
exit 0
