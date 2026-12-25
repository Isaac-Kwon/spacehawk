#requires -Version 5.1
<#
.SYNOPSIS
    Runs the application in its test mode (milestone M2) and collects the evidence.

.DESCRIPTION
    CI HARNESS ONLY. Product code never calls PowerShell (KICKOFF rule 11).

    Runs `spacehawk --smoke <dir> --report <path> --auto-exit-ms N` on a fixture folder made
    here, on Program Files and on the system drive. In that mode the application fills the
    screen, scans the folder, walks through its pages and dialogs in English and Korean by
    itself, and closes. It shows the confirmation dialogs, but refuses every action that
    deletes something or starts another program. On CI, `hawk snapshot` first saves a snapshot
    of the fixture into the folder of the application, for the changes tab.

    Reports (*.txt), logs (*.log), screenshots (*.png) and summary.md are written to the
    output folder. There is one screenshot of each step, named after its number and the name
    of the step, and a few of the scan with the seconds since the start. Every check runs even
    when an earlier one failed; the exit code is 1 if any check FAILED.

    The checks open windows and take screenshots of the primary screen, and the second one
    reads the metadata of Program Files. Ask the owner before running this on their machine.

.EXAMPLE
    .\ci\run-gui.ps1 -BinDir target\release -OutDir gui-out
#>
[CmdletBinding()]
param(
    [string]$BinDir = 'target\release',
    [string]$OutDir = 'gui-out',
    [string]$LargeDir = $env:ProgramFiles
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# The application writes UTF-8; without this Korean names are garbled in the CI log.
try {
    [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
}
catch {
    Write-Host "note: the console encoding could not be set: $($_.Exception.Message)"
}

$onCi = $env:GITHUB_ACTIONS -eq 'true'
$exeName = 'spacehawk.exe'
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
    Add-Note "System.Windows.Forms could not be loaded, no screenshots: $($_.Exception.Message)"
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

# Setting the cursor position raises no pointer events, so the click is injected with the
# WinRT InputInjector, as in run-feasibility.ps1. Only on CI: it takes over the mouse.
$injector = $null
if ($onCi -and $desktopAvailable) {
    try {
        $injectorType = [Windows.UI.Input.Preview.Injection.InputInjector, Windows.UI.Input.Preview.Injection, ContentType = WindowsRuntime]
        $mouseInfoType = [Windows.UI.Input.Preview.Injection.InjectedInputMouseInfo, Windows.UI.Input.Preview.Injection, ContentType = WindowsRuntime]
        $mouseOptionsType = [Windows.UI.Input.Preview.Injection.InjectedInputMouseOptions, Windows.UI.Input.Preview.Injection, ContentType = WindowsRuntime]
        $injector = $injectorType::TryCreate()
    }
    catch {
        Add-Note "No mouse input can be injected: $($_.Exception.Message)"
    }
}

function Send-Mouse([string]$Option, [int]$DeltaX) {
    $info = [Activator]::CreateInstance($script:mouseInfoType)
    $info.MouseOptions = [Enum]::Parse($script:mouseOptionsType, $Option)
    $info.DeltaX = $DeltaX
    $list = [Activator]::CreateInstance([System.Collections.Generic.List`1].MakeGenericType($script:mouseInfoType))
    $list.Add($info)
    $script:injector.InjectMouseInput($list)
}

function Send-Click([int]$X, [int]$Y) {
    if ($null -eq $script:injector) { return }
    try {
        [System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point($X, $Y)
        Send-Mouse 'Move' 2
        Start-Sleep -Milliseconds 60
        Send-Mouse 'LeftDown' 0
        Start-Sleep -Milliseconds 40
        Send-Mouse 'LeftUp' 0
    }
    catch {
        Add-Note "Injecting a click failed: $($_.Exception.Message)"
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

# The current step, or nothing while the application is writing it. The name becomes a part
# of a file name, so anything else than a plain word is ignored.
function Read-Step([string]$Path) {
    try {
        $text = [System.IO.File]::ReadAllText($Path)
        if ($text -cmatch '^[a-z_]+$') { return $text }
    }
    catch {
        # Not written yet, or being written.
    }
    return ''
}

function Get-Verdict([string]$ReportPath, $ExitCode) {
    $codeText = Format-ExitCode $ExitCode
    if ($ExitCode -eq 2) {
        return @{ Status = 'FAIL'; Reason = 'usage error (exit code 2)' }
    }
    $lines = @(Read-Lines $ReportPath | Where-Object { $_ -cmatch '^RESULT:' })
    if ($lines.Count -eq 0) {
        return @{ Status = 'FAIL'; Reason = "no report with a RESULT line (exit code $codeText)" }
    }
    $last = $lines[$lines.Count - 1]
    if ($last -cnotmatch '^RESULT: (PASS|FAIL)(?:\s+(.*))?$') {
        return @{ Status = 'FAIL'; Reason = "unrecognized result line '$last' (exit code $codeText)" }
    }
    $status = $Matches[1]
    $reason = "$($Matches[2])".Trim()
    $expected = @{ PASS = 0; FAIL = 1 }[$status]
    if ($null -ne $ExitCode -and $ExitCode -ne $expected) {
        return @{ Status = 'FAIL'; Reason = "report says $status but the exit code is $codeText" }
    }
    return @{ Status = $status; Reason = $reason }
}

function Invoke-GuiSmoke([string]$Name, [string]$Dir, [int]$AutoExitMs) {
    if ($script:onCi) { Write-Host "::group::$Name" }
    Write-Host "==> $Name ($Dir)"
    $status = 'FAIL'
    $reason = ''
    $process = $null
    $report = Join-Path $script:OutDir "$Name.txt"
    # The application writes the name of the step it shows here.
    $stepFile = Join-Path $script:OutDir "$Name.step"
    $stdout = Join-Path $script:OutDir "$Name.stdout.log"
    $stderr = Join-Path $script:OutDir "$Name.stderr.log"
    try {
        # A report left over from an earlier local run must not count.
        foreach ($old in $report, $stepFile) {
            if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Force }
        }
        $arguments = @('--smoke', $Dir, '--report', $report, '--auto-exit-ms', "$AutoExitMs")
        $line = @($arguments | ForEach-Object { ConvertTo-Argument $_ }) -join ' '
        Write-Host "$script:exeName $line"
        $limitMs = $AutoExitMs + 30000
        $watch = [System.Diagnostics.Stopwatch]::StartNew()
        $process = Start-Process -FilePath (Join-Path $script:BinDir $script:exeName) `
            -ArgumentList $line -NoNewWindow -PassThru `
            -RedirectStandardOutput $stdout -RedirectStandardError $stderr
        # Without touching Handle now, ExitCode stays empty after the process has ended.
        try {
            $null = $process.Handle
        }
        catch {
            Add-Note "${Name}: the process ended before its handle was opened, the exit code may be unknown"
        }

        # One screenshot of each step, once its dialog has faded in and its treemap is drawn.
        # A step stays for at least 2.2 seconds.
        $settleMs = 1400
        $shown = ''
        $since = 0
        $number = 0
        $taken = $true
        $clicked = $true
        $scanShots = 0
        $nextScanShot = 1000
        while ($watch.ElapsedMilliseconds -lt $limitMs) {
            if ($process.WaitForExit(150)) { break }
            $now = $watch.ElapsedMilliseconds
            $step = Read-Step $stepFile
            if ($step -and $step -cne $shown) {
                $shown = $step
                $since = $now
                $number++
                $taken = $false
                $clicked = $false
            }
            # The largest block is at the left of the map, its title bar at the top. These
            # places are those of the 1024 x 768 screen of the runners.
            if (-not $clicked -and $now - $since -ge 700) {
                $clicked = $true
                if ($shown -ceq 'click_block') { Send-Click 200 600 }
                if ($shown -ceq 'click_title') { Send-Click 200 487 }
                if ($shown -ceq 'full_treemap') { Send-Click 512 14 }
            }
            if ($shown -ceq 'scan') {
                # Partial results: the first ones early, later ones rarely.
                if ($now -ge $nextScanShot -and $scanShots -lt 12) {
                    $scanShots++
                    $second = [int]($now / 1000)
                    Save-Screenshot (Join-Path $script:OutDir ('{0}-{1:00}-scan-{2:000}s.png' -f $Name, $number, $second))
                    $nextScanShot = $now + 1000 * $scanShots
                }
            }
            elseif (-not $taken -and $now - $since -ge $settleMs) {
                $taken = $true
                Save-Screenshot (Join-Path $script:OutDir ('{0}-{1:00}-{2}.png' -f $Name, $number, $shown))
            }
        }
        if (Test-Path -LiteralPath $stepFile) {
            Remove-Item -LiteralPath $stepFile -Force -ErrorAction SilentlyContinue
        }
        if ($process.HasExited) {
            $process.WaitForExit()
            $verdict = Get-Verdict $report $process.ExitCode
            $status = $verdict.Status
            $reason = $verdict.Reason
        }
        else {
            # Also covers a blocking message box, e.g. "install the Windows App Runtime".
            $reason = "harness timeout after $limitMs ms"
        }
    }
    catch {
        $status = 'FAIL'
        $reason = "harness error: $($_.Exception.Message)"
    }
    finally {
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

    [void]$script:results.Add([pscustomobject]@{ Name = $Name; Status = $status; Reason = $reason })
    Read-Lines $report | ForEach-Object { Write-Host $_ }
    if (@(Read-Lines $stderr).Count -gt 0) {
        Write-Host "---- $Name stderr (last 60 lines) ----"
        Get-Content -LiteralPath $stderr -Tail 60 -Encoding UTF8 | ForEach-Object { Write-Host $_ }
    }
    Write-Host "==> ${Name}: $status $reason"
    if ($script:onCi) {
        Write-Host '::endgroup::'
        if ($status -eq 'FAIL') { Write-Host "::error::gui ${Name}: $reason" }
    }
}

# A file of the given size with non-zero content.
function New-FixtureFile([string]$Path, [int]$Size) {
    $bytes = New-Object byte[] $Size
    (New-Object System.Random($Size)).NextBytes($bytes)
    [System.IO.File]::WriteAllBytes($Path, $bytes)
}

# Name and size of everything below a folder: the test mode must leave it as it was.
function Get-FolderState([string]$Path) {
    return @(Get-ChildItem -LiteralPath $Path -Recurse -Force |
        Sort-Object FullName |
        ForEach-Object { "$($_.FullName)|$($_.Length)" }) -join "`n"
}

# ---- Checks -------------------------------------------------------------------------

# The script stays pure ASCII: Windows PowerShell 5.1 reads a file without a byte order
# mark in the ANSI code page. These are the Hangul syllables of "hangeul".
$koreanName = -join [char[]]@(0xD55C, 0xAE00)

# The icon that Explorer shows for the program. A program without one gets a general icon, so
# this looks for the dark blue at the left edge of the logo (#0F2341).
if ($desktopAvailable) {
    $status = 'FAIL'
    try {
        $icon = [System.Drawing.Icon]::ExtractAssociatedIcon((Join-Path $BinDir $exeName))
        $image = $icon.ToBitmap()
        $image.Save((Join-Path $OutDir 'program-icon.png'), [System.Drawing.Imaging.ImageFormat]::Png)
        $color = $image.GetPixel(1, [int]($image.Height / 2))
        $reason = "the color at the left edge is $color"
        $distance = [Math]::Abs($color.R - 0x0F) + [Math]::Abs($color.G - 0x23) + [Math]::Abs($color.B - 0x41)
        if ($color.A -eq 255 -and $distance -le 12) { $status = 'PASS' }
        $image.Dispose()
        $icon.Dispose()
    }
    catch {
        $reason = "the icon could not be read: $($_.Exception.Message)"
    }
    if ($status -eq 'FAIL') { Write-Host "::error::gui program-icon: $reason" }
    [void]$results.Add([pscustomobject]@{ Name = 'program-icon'; Status = $status; Reason = $reason })
}

$fixture = Join-Path $env:USERPROFILE ('spacehawk-gui-' + [Guid]::NewGuid().ToString('N'))
$fixtureCreated = $false
$snapshot = ''
try {
    try {
        [void][System.IO.Directory]::CreateDirectory($fixture)
        $fixtureCreated = $true
        $sub = Join-Path $fixture 'photos'
        $deep = Join-Path $sub 'raw\2025'
        $many = Join-Path $fixture 'many'
        foreach ($folder in $deep, $many, (Join-Path $fixture 'empty-folder')) {
            [void][System.IO.Directory]::CreateDirectory($folder)
        }
        New-FixtureFile (Join-Path $fixture 'disk.vhdx') (6 * 1024 * 1024)
        New-FixtureFile (Join-Path $fixture 'notes.txt') 5000
        New-FixtureFile (Join-Path $fixture 'noextension') 40000
        New-FixtureFile (Join-Path $fixture "$koreanName.txt") 123456
        New-FixtureFile (Join-Path $sub 'one.jpg') (3 * 1024 * 1024)
        New-FixtureFile (Join-Path $sub 'two.jpg') (2 * 1024 * 1024)
        New-FixtureFile (Join-Path $deep 'three.raw') (4 * 1024 * 1024)
        foreach ($index in 1..300) {
            New-FixtureFile (Join-Path $many ('file-{0:000}.log' -f $index)) (1000 * $index)
        }
        # Something for every kind of cleanup hint that a user folder can have.
        $hints = @(
            @('web\package.json', 300),
            @('web\node_modules\left-pad\index.js', 700000),
            @("$koreanName\node_modules\a-package-with-a-long-name\distribution\index.js", 90000),
            @('crate\Cargo.toml', 200),
            @('crate\target\debug\crate.exe', 1500000),
            @('wsl\ext4.vhdx', 2500000),
            @('.nuget\packages\library\1.0.0\library.dll', 400000),
            @('AppData\Local\Temp\setup.tmp', 200000)
        )
        foreach ($hint in $hints) {
            $path = Join-Path $fixture $hint[0]
            [void][System.IO.Directory]::CreateDirectory((Split-Path -Parent $path))
            New-FixtureFile $path $hint[1]
        }
        [System.IO.File]::SetLastWriteTimeUtc((Join-Path $deep 'three.raw'), [DateTime]::UtcNow.AddYears(-3))
        # A snapshot for the changes tab, and then some changes. It goes into the folder of the
        # application, so only on a CI machine.
        if ($onCi) {
            $snapshots = Join-Path $env:LOCALAPPDATA 'spacehawk\snapshots'
            [void][System.IO.Directory]::CreateDirectory($snapshots)
            $snapshot = Join-Path $snapshots 'gui-check.hawksnap'
            & (Join-Path $BinDir 'hawk.exe') snapshot $fixture --out $snapshot | Write-Host
            if ($LASTEXITCODE -ne 0) { throw "hawk snapshot ended with $LASTEXITCODE" }
            [System.IO.File]::Delete((Join-Path $sub 'one.jpg'))
            New-FixtureFile (Join-Path $sub 'new.jpg') (5 * 1024 * 1024)
            New-FixtureFile (Join-Path $fixture 'notes.txt') 50000
        }
        $before = Get-FolderState $fixture
        Invoke-GuiSmoke 'smoke-fixture' $fixture 240000
        if ($onCi) {
            $lines = @(Read-Lines (Join-Path $OutDir 'smoke-fixture.txt'))
            foreach ($wanted in '^old_files: ok, [1-9]', '^builds: ok, [1-9]',
                '^empty_folders: ok, [1-9]', '^basket: ok, 3 ',
                '^click_block: ok, 1 split', '^click_title: ok, merged',
                '^kinds: ok, [1-9]', '^compare: ok, [1-9]', '^compare_folder: ok, [1-9]') {
                $found = @($lines | Where-Object { $_ -cmatch $wanted }).Count -gt 0
                [void]$results.Add([pscustomobject]@{
                        Name = 'fixture-found'; Status = $(if ($found) { 'PASS' } else { 'FAIL' }); Reason = $wanted
                    })
            }
        }
        $unchanged = (Get-FolderState $fixture) -ceq $before
        $reason = 'the fixture is unchanged'
        $status = 'PASS'
        if (-not $unchanged) {
            $status = 'FAIL'
            $reason = 'the test mode changed the scanned folder'
            Write-Host "::error::gui fixture-unchanged: $reason"
        }
        [void]$results.Add([pscustomobject]@{ Name = 'fixture-unchanged'; Status = $status; Reason = $reason })
    }
    catch {
        [void]$results.Add([pscustomobject]@{
                Name = 'fixture'; Status = 'FAIL'; Reason = "harness error: $($_.Exception.Message)"
            })
    }

    Invoke-GuiSmoke 'smoke-program-files' $LargeDir 420000
    # A whole drive goes through the MFT scanner and shows the space reconciliation.
    Invoke-GuiSmoke 'smoke-drive' "$env:SystemDrive\" 420000
}
finally {
    if ($snapshot) { Remove-Item -LiteralPath $snapshot -ErrorAction SilentlyContinue }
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
    if ($flat.Length -gt 300) { $flat = $flat.Substring(0, 300) + '...' }
    return $flat
}

$summary = New-Object System.Text.StringBuilder
[void]$summary.AppendLine('## Interface checks')
[void]$summary.AppendLine()
foreach ($note in $notes) { [void]$summary.AppendLine("- Note: $note") }
[void]$summary.AppendLine()
[void]$summary.AppendLine('| Check | Status | Reason |')
[void]$summary.AppendLine('|---|---|---|')
foreach ($result in $results) {
    [void]$summary.AppendLine("| $($result.Name) | $($result.Status) | $(ConvertTo-Cell $result.Reason) |")
}
foreach ($result in $results) {
    $lines = @(Read-Lines (Join-Path $OutDir "$($result.Name).txt"))
    if ($lines.Count -eq 0) { continue }
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('<details>')
    [void]$summary.AppendLine("<summary>$($result.Name): $($result.Status)</summary>")
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('````text')
    foreach ($line in $lines) { [void]$summary.AppendLine($line) }
    [void]$summary.AppendLine('````')
    [void]$summary.AppendLine()
    [void]$summary.AppendLine('</details>')
}

$summaryPath = Join-Path $OutDir 'summary.md'
# UTF-8 without a byte order mark: the file is appended to the job summary as it is.
[System.IO.File]::WriteAllText($summaryPath, $summary.ToString(), (New-Object System.Text.UTF8Encoding($false)))

Write-Host ''
foreach ($result in $results) {
    Write-Host ('{0,-24} {1,-5} {2}' -f $result.Name, $result.Status, $result.Reason)
}
Write-Host "Summary written to $summaryPath"

$failed = @($results | Where-Object { $_.Status -eq 'FAIL' })
if ($failed.Count -gt 0) {
    Write-Host "$($failed.Count) check(s) FAILED"
    exit 1
}
exit 0
