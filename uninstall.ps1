$ErrorActionPreference = "Stop"
$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\TreeAnalyzer"

if (Test-Path -LiteralPath $installDirectory) {
    Remove-Item -LiteralPath $installDirectory -Recurse -Force
}

$separator = [IO.Path]::PathSeparator
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$segments = @(
    $userPath -split [regex]::Escape([string]$separator) |
        Where-Object { $_ -and $_.TrimEnd('\') -ine $installDirectory.TrimEnd('\') }
)
[Environment]::SetEnvironmentVariable("Path", ($segments -join $separator), "User")

Write-Output "Uninstalled tree-analyzer. Scan history and settings were kept."
