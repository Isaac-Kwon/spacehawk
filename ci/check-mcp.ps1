<#
.SYNOPSIS
    Talks to `hawk mcp` the way an AI client does.
.DESCRIPTION
    CI runs this. The server only reads; the script writes and removes one fixture folder in the
    user profile, and connects and disconnects one network drive to the share of this computer's
    own drive. It ends with 1 if a check fails. Pure ASCII, like check-cli.ps1.
#>
[CmdletBinding()]
param([string]$BinDir = 'target\release')

$ErrorActionPreference = 'Stop'
$hawk = (Resolve-Path (Join-Path $BinDir 'hawk.exe')).Path
$script:failed = 0
$script:requests = 0

function Test-That([string]$What, [bool]$Holds, $Seen) {
    if ($Holds) { Write-Host "ok    $What" }
    else {
        Write-Host "FAIL  $What"
        Write-Host "      seen: $Seen"
        $script:failed++
    }
}

function Start-Server([string]$Arguments) {
    $start = New-Object System.Diagnostics.ProcessStartInfo $hawk, $Arguments
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.StandardOutputEncoding = New-Object System.Text.UTF8Encoding $false
    [System.Diagnostics.Process]::Start($start)
}

function Send-Request($Server, [string]$Method, $Params) {
    $script:requests++
    $request = @{ jsonrpc = '2.0'; id = $script:requests; method = $Method; params = $Params }
    $bytes = [System.Text.Encoding]::UTF8.GetBytes(($request | ConvertTo-Json -Depth 9 -Compress) + "`n")
    $Server.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
    $Server.StandardInput.BaseStream.Flush()
    $line = $Server.StandardOutput.ReadLineAsync()
    if (-not $line.Wait(90000)) { throw "no answer to $Method" }
    $line.Result | ConvertFrom-Json
}

function Use-Tool($Server, [string]$Name, $Arguments) {
    (Send-Request $Server 'tools/call' @{ name = $Name; arguments = $Arguments }).result
}

function Stop-Server($Server) {
    $Server.StandardInput.Close()
    $ended = $Server.WaitForExit(10000)
    Test-That 'the server ends with its input' ($ended -and $Server.ExitCode -eq 0) $Server.ExitCode
    if (-not $ended) { $Server.Kill() }
}

$hello = @{
    protocolVersion = '2025-11-25'
    capabilities = @{}
    clientInfo = @{ name = 'check'; version = '1' }
}
# The Hangul syllables of "hangeul".
$korean = -join [char[]]@(0xD55C, 0xAE00)
$fixture = Join-Path $env:USERPROFILE ('spacehawk-mcp-' + [Guid]::NewGuid().ToString('N'))
$letter = 'Y:'
$server = $null
try {
    [void][System.IO.Directory]::CreateDirectory((Join-Path $fixture 'sub'))
    [System.IO.File]::WriteAllBytes((Join-Path $fixture "sub\$korean.iso"), (New-Object byte[] 300000))

    $server = Start-Server 'mcp'
    $answer = Send-Request $server 'initialize' $hello
    Test-That 'initialize' ($answer.result.serverInfo.name -eq 'spacehawk') $answer
    $drives = (Use-Tool $server 'list_drives' @{}).structuredContent.drives
    Test-That 'drives' (@($drives | Where-Object path -EQ 'C:\').Count -eq 1) ($drives | ConvertTo-Json)

    $scan = Use-Tool $server 'scan' @{ path = $fixture }
    Test-That 'scan' ($scan.structuredContent.state -eq 'done') $scan.content[0].text
    $id = $scan.structuredContent.scan_id
    $found = Use-Tool $server 'search' @{ scan_id = $id; query = "$korean.iso" }
    Test-That 'search with a Korean name' ($found.structuredContent.entries[0].path -like "*$korean.iso") $found.content[0].text
    $slashes = Use-Tool $server 'list_folder' @{ scan_id = $id; path = ($fixture.ToLower() -replace '\\', '/') + '/SUB/' }
    Test-That 'a path in another spelling' ($slashes.structuredContent.files -eq 1) $slashes.content[0].text

    foreach ($path in '\\localhost\C$', '//localhost/C$', '\\?\C:\', '\\.\C:', 'C:Windows', 'C:\Windows:x', 'C:\nul') {
        $refused = Use-Tool $server 'scan' @{ path = $path }
        Test-That "refuses $path" ([bool]$refused.isError) $refused.content[0].text
    }
    # A junction that every Windows has.
    $link = Use-Tool $server 'scan' @{ path = 'C:\Documents and Settings' }
    Test-That 'refuses a junction' ([bool]$link.isError -and $link.content[0].text -like '*link*') $link.content[0].text

    # Windows PowerShell and PowerShell 7 treat the errors of programs differently.
    cmd /c "net use $letter \\localhost\C`$ >nul 2>&1"
    if ($LASTEXITCODE -eq 0) {
        $network = Use-Tool $server 'scan' @{ path = "$letter\"; wait_seconds = 5 }
        Test-That 'refuses a network drive' ([bool]$network.isError -and $network.content[0].text -like '*network drive*') $network.content[0].text
    } else {
        Write-Host 'skip  refuses a network drive: it could not be connected'
    }
    Stop-Server $server

    $server = Start-Server "mcp --allow `"$fixture`""
    [void](Send-Request $server 'initialize' $hello)
    $inside = Use-Tool $server 'scan' @{ path = "$fixture\sub" }
    Test-That 'scans what is allowed' ($inside.structuredContent.state -eq 'done') $inside.content[0].text
    foreach ($path in 'C:\', "$fixture\..", "$fixture-other") {
        $outside = Use-Tool $server 'scan' @{ path = $path }
        Test-That "does not leave the allowed folder: $path" ([bool]$outside.isError -and $outside.content[0].text -like '*outside*') $outside.content[0].text
    }
    Stop-Server $server
} finally {
    if ($server -and -not $server.HasExited) { $server.Kill() }
    cmd /c "net use $letter /delete /y >nul 2>&1"
    Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
}

if ($script:failed -gt 0) {
    Write-Host "$script:failed checks failed"
    exit 1
}
Write-Host 'all checks passed'
exit 0
