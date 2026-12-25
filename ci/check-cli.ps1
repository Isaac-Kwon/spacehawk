<#
.SYNOPSIS
    Uses hawk the way a PowerShell script would: JSON output and Tab completion.
.DESCRIPTION
    CI runs this in Windows PowerShell 5.1 and in PowerShell 7. hawk only reads; the script
    writes and removes one fixture folder in the user profile. It ends with 1 if a check fails.
    The script stays pure ASCII, because Windows PowerShell 5.1 reads a file without a byte
    order mark in the ANSI code page.
#>
[CmdletBinding()]
param([string]$BinDir = 'target\release')

$ErrorActionPreference = 'Stop'
$hawk = (Resolve-Path (Join-Path $BinDir 'hawk.exe')).Path
$env:PATH = (Split-Path $hawk) + ';' + $env:PATH
$script:failed = 0

function Test-That([string]$What, [bool]$Holds, $Seen) {
    if ($Holds) { Write-Host "ok    $What" }
    else {
        Write-Host "FAIL  $What"
        Write-Host "      seen: $Seen"
        $script:failed++
    }
}

# What Tab offers at the end of the line. File names, which PowerShell offers where hawk's
# script returns nothing, have another result type.
function Get-Completion([string]$Line) {
    $all = (TabExpansion2 -inputScript $Line -cursorColumn $Line.Length).CompletionMatches
    @($all | Where-Object { $_.ResultType -eq 'ParameterValue' } |
            ForEach-Object { $_.CompletionText })
}

Write-Host "PowerShell $($PSVersionTable.PSVersion)"

# The Hangul syllables of "hangeul".
$korean = -join [char[]]@(0xD55C, 0xAE00)
$fixture = Join-Path $env:USERPROFILE ('spacehawk-cli-' + [Guid]::NewGuid().ToString('N'))
try {
    [void][System.IO.Directory]::CreateDirectory((Join-Path $fixture 'sub'))
    [void][System.IO.Directory]::CreateDirectory((Join-Path $fixture 'nothing'))
    [System.IO.File]::WriteAllBytes((Join-Path $fixture "sub\$korean.iso"), (New-Object byte[] 300000))
    [System.IO.File]::WriteAllBytes((Join-Path $fixture 'small.txt'), (New-Object byte[] 5000))

    # The console code page is left as it is on purpose.
    $found = hawk find $fixture *.iso --json | ConvertFrom-Json
    Test-That 'find: a Korean name survives the pipe' `
        ($found.ok -and @($found.entries).Count -eq 1 -and $found.entries[0].path.EndsWith("$korean.iso")) `
        ($found | ConvertTo-Json -Compress -Depth 5)
    Test-That 'find: sizes are numbers' ($found.entries[0].logical -eq 300000) $found.entries[0].logical

    foreach ($command in 'scan', 'tree', 'types', 'info', 'hints', 'old', 'builds', 'empty') {
        $text = hawk $command $fixture --json
        $result = $text | ConvertFrom-Json
        Test-That "${command}: valid JSON" `
            ($LASTEXITCODE -eq 0 -and $result.ok -and $result.command -eq $command) $text
    }

    $tree = (hawk tree $fixture --json --files | ConvertFrom-Json).tree
    $parts = ($tree.children | Measure-Object allocated -Sum).Sum + $tree.hidden.allocated
    Test-That 'tree: the parts add up' ($parts -eq $tree.allocated) "$parts of $($tree.allocated)"

    $snapshot = Join-Path $fixture 'before.hawksnap'
    hawk snapshot $fixture --out $snapshot | Out-Null
    [System.IO.File]::WriteAllBytes((Join-Path $fixture 'new.bin'), (New-Object byte[] 2097152))
    $diff = hawk diff $snapshot $fixture --json | ConvertFrom-Json
    Test-That 'diff: names the new file' `
        ($diff.ok -and @($diff.changes | Where-Object { $_.name -eq 'new.bin' }).Count -eq 1) `
        ($diff | ConvertTo-Json -Compress -Depth 5)

    $missing = hawk scan (Join-Path $fixture 'missing') --json
    Test-That 'a failure is JSON too, with exit code 1' `
        ($LASTEXITCODE -eq 1 -and -not ($missing | ConvertFrom-Json).ok) $missing

    $drives = (hawk drives --json | ConvertFrom-Json).drives
    $system = $drives | Where-Object { $_.letter -eq $env:SystemDrive }
    Test-That 'drives: the system drive has a size' `
        ($system.state -eq 'ready' -and $system.capacity -gt $system.free -and $system.free -gt 0) `
        ($drives | ConvertTo-Json -Compress)
    hawk drives | Write-Host
    hawk tree $fixture --files | Write-Host
}
finally {
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}

hawk completions powershell | Out-String | Invoke-Expression
foreach ($case in @(
        @('hawk fi', 'find'),
        @('hawk ', 'scan'),
        @('hawk help tr', 'tree'),
        @('hawk bench tr', 'treemap'),
        @('hawk scan C:\ --t', '--top'),
        @('hawk scan C:\ --t', '--threads'),
        @('hawk scan C:\ --j', '--json'),
        @('hawk.exe find C:\ *.iso --fo', '--folders')
    )) {
    $offered = Get-Completion $case[0]
    Test-That "Tab after '$($case[0])' offers $($case[1])" ($offered -contains $case[1]) ($offered -join ' ')
}
# Windows PowerShell 5.1 asks the script only after the first letter of an option.
foreach ($line in 'hawk scan C:\ -', 'hawk scan C:\ --') {
    $offered = Get-Completion $line
    if ($PSVersionTable.PSVersion.Major -ge 6) {
        Test-That "Tab after '$line' offers --json" ($offered -contains '--json') ($offered -join ' ')
    }
    else { Write-Host "note  Tab after '$line' offers: $($offered -join ' ')" }
}
foreach ($line in 'hawk scan ', 'hawk scan C:\ --top ') {
    $offered = Get-Completion $line
    Test-That "Tab after '$line' offers nothing of hawk" ($offered.Count -eq 0) ($offered -join ' ')
}
$offered = Get-Completion 'hawk scan C:\ --json --j'
Test-That 'an option is not offered twice' ($offered -notcontains '--json') ($offered -join ' ')

if ($script:failed -gt 0) {
    Write-Host "$($script:failed) checks failed"
    exit 1
}
Write-Host 'all checks passed'
exit 0
