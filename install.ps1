param(
    [string]$BinaryPath = (Join-Path $PSScriptRoot "tree-analyzer.exe")
)

$ErrorActionPreference = "Stop"
$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\TreeAnalyzer"

if (-not (Test-Path -LiteralPath $BinaryPath -PathType Leaf)) {
    throw "Executable not found: $BinaryPath"
}

New-Item -ItemType Directory -Path $installDirectory -Force | Out-Null
Copy-Item -LiteralPath $BinaryPath -Destination (Join-Path $installDirectory "tree-analyzer.exe") -Force

$separator = [IO.Path]::PathSeparator
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$segments = @($userPath -split [regex]::Escape([string]$separator) | Where-Object { $_ })
if (-not ($segments | Where-Object { $_.TrimEnd('\') -ieq $installDirectory.TrimEnd('\') })) {
    $segments += $installDirectory
    [Environment]::SetEnvironmentVariable("Path", ($segments -join $separator), "User")
}

if (-not (($env:Path -split [regex]::Escape([string]$separator)) | Where-Object { $_.TrimEnd('\') -ieq $installDirectory.TrimEnd('\') })) {
    $env:Path = "$installDirectory$separator$env:Path"
}

Write-Output "Installed tree-analyzer for the current user."
Write-Output "Open a new terminal if the command is not immediately available."
