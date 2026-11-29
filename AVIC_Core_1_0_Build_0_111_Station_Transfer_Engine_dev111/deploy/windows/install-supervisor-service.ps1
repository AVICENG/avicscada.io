[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$BinaryPath,
    [string]$StateDirectory = "$env:ProgramData\AVIC\Supervisor"
)

$ErrorActionPreference = "Stop"
$ServiceName = "AVICSupervisor"

$resolvedBinary = (Resolve-Path -LiteralPath $BinaryPath).Path
if (-not (Test-Path -LiteralPath $resolvedBinary -PathType Leaf)) {
    throw "Supervisor executable not found: $resolvedBinary"
}

New-Item -ItemType Directory -Force -Path $StateDirectory | Out-Null
$StateDirectory = (Resolve-Path -LiteralPath $StateDirectory).Path

$existing = & sc.exe query $ServiceName 2>$null
if ($LASTEXITCODE -eq 0) {
    throw "Service $ServiceName already exists; refusing to overwrite it."
}

$quote = [char]34
$binPath = $quote + $resolvedBinary + $quote + " --service --state-dir " + $quote + $StateDirectory + $quote
& sc.exe create $ServiceName ("binPath= " + $binPath) "start= auto" ("obj= NT SERVICE\" + $ServiceName) "DisplayName= AVIC Supervisor"
if ($LASTEXITCODE -ne 0) { throw "sc.exe create failed with exit code $LASTEXITCODE" }

& sc.exe sidtype $ServiceName unrestricted
if ($LASTEXITCODE -ne 0) { throw "sc.exe sidtype failed with exit code $LASTEXITCODE" }

$servicePrincipal = "NT SERVICE\" + $ServiceName
& icacls.exe $StateDirectory /inheritance:r /grant:r ($servicePrincipal + ":(OI)(CI)F") "SYSTEM:(OI)(CI)F" "BUILTIN\Administrators:(OI)(CI)F"
if ($LASTEXITCODE -ne 0) { throw "Failed to secure Supervisor state directory ACL" }

& sc.exe description $ServiceName "AVIC native process Supervisor and Worker watchdog"
& sc.exe failure $ServiceName "reset= 86400" "actions= restart/5000/restart/10000/restart/30000"
if ($LASTEXITCODE -ne 0) { throw "Failed to configure automatic service recovery" }
& sc.exe failureflag $ServiceName 1

& sc.exe start $ServiceName
if ($LASTEXITCODE -ne 0) { throw "Failed to start $ServiceName" }

Write-Host "AVIC Supervisor service installed and started."
Write-Host "State directory: $StateDirectory"
