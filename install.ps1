<#
.SYNOPSIS
  Install Tree Analyzer (latest release, SHA-256 verified).
.EXAMPLE
  irm https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.ps1 | iex
.EXAMPLE
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.ps1))) -Portable
#>
param(
    [switch]$Portable,
    [string]$Version = "latest",
    [string]$Dir,
    [string]$BinaryPath
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = "nullbytex86/tree-analyzer"
$asset = "tree-analyzer-windows-x86_64.zip"
if ($env:TA_PORTABLE) { $Portable = $true }
if ($Portable) {
    $target = if ($Dir) { $Dir } else { Join-Path (Get-Location) "tree-analyzer-portable" }
} else {
    $target = if ($Dir) { $Dir } else { Join-Path $env:LOCALAPPDATA "Programs\TreeAnalyzer" }
}

function Install-Binary([string]$exe) {
    New-Item -ItemType Directory -Path $target -Force | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $target "tree-analyzer.exe") -Force
}

$local = if ($BinaryPath) { $BinaryPath } elseif ($PSScriptRoot) { Join-Path $PSScriptRoot "tree-analyzer.exe" } else { $null }
if ($local -and (Test-Path -LiteralPath $local -PathType Leaf)) {
    # Running from an extracted release archive: install the bundled binary.
    Install-Binary $local
} else {
    if ($Version -eq "latest") {
        $base = "https://github.com/$repo/releases/latest/download"
    } else {
        $base = "https://github.com/$repo/releases/download/$Version"
    }
    $work = Join-Path ([IO.Path]::GetTempPath()) ("tree-analyzer-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
        Write-Host "Downloading Tree Analyzer ($Version)..."
        $zip = Join-Path $work $asset
        Invoke-WebRequest -Uri "$base/$asset" -OutFile $zip -UseBasicParsing
        Invoke-WebRequest -Uri "$base/SHA256SUMS.txt" -OutFile (Join-Path $work "SHA256SUMS.txt") -UseBasicParsing

        $line = Get-Content (Join-Path $work "SHA256SUMS.txt") | Where-Object { $_ -match [regex]::Escape($asset) } | Select-Object -First 1
        if (-not $line) { throw "No checksum for $asset in SHA256SUMS.txt" }
        $expected = ($line -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($expected -ne $actual) { throw "Checksum mismatch for $asset (expected $expected, got $actual). Nothing was installed." }
        Write-Host "SHA-256 verified."

        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $work "x") -Force
        Install-Binary (Join-Path $work "x\tree-analyzer.exe")
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

$exePath = Join-Path $target "tree-analyzer.exe"
if ($Portable) {
    Write-Host "Portable copy ready: $exePath"
    return
}

$sep = [IO.Path]::PathSeparator
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$segments = @($userPath -split [regex]::Escape([string]$sep) | Where-Object { $_ })
if (-not ($segments | Where-Object { $_.TrimEnd('\') -ieq $target.TrimEnd('\') })) {
    $segments += $target
    [Environment]::SetEnvironmentVariable("Path", ($segments -join $sep), "User")
}
if (-not (($env:Path -split [regex]::Escape([string]$sep)) | Where-Object { $_.TrimEnd('\') -ieq $target.TrimEnd('\') })) {
    $env:Path = "$target$sep$env:Path"
}

Write-Host "Installed: $exePath"
Write-Host "Run: tree-analyzer   (open a new terminal if it is not found yet)"
