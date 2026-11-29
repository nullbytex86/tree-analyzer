$ErrorActionPreference = "Stop"
$repositoryRoot = Split-Path -Parent $PSScriptRoot
$targetDirectory = Join-Path $env:TEMP "tree-analyzer-benchmark-build"
$env:CARGO_TARGET_DIR = $targetDirectory

Push-Location $repositoryRoot
try {
    cargo build --release --example benchmark
    if ($LASTEXITCODE -ne 0) {
        throw "Benchmark build failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

$benchmark = Join-Path $targetDirectory "release\examples\benchmark.exe"
$driveRoot = [IO.Path]::GetPathRoot($env:TEMP)
$availableBytes = ([IO.DriveInfo]::new($driveRoot)).AvailableFreeSpace
if ($availableBytes -lt 8GB) {
    throw "At least 8 GiB of free space is required for the full benchmark matrix."
}

foreach ($count in @(10000, 100000, 1000000)) {
    $stdout = Join-Path $env:TEMP ("tree-analyzer-benchmark-" + [guid]::NewGuid().ToString("N") + ".out")
    $stderr = "$stdout.err"
    $process = Start-Process -FilePath $benchmark -ArgumentList "$count" -PassThru -NoNewWindow `
        -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $peakWorkingSet = 0L
    # Cache the process handle; otherwise ExitCode can be null after the process exits.
    $null = $process.Handle
    try {
        while (-not $process.HasExited) {
            try {
                $sample = Get-Process -Id $process.Id -ErrorAction Stop
                if ($sample.PeakWorkingSet64 -gt $peakWorkingSet) {
                    $peakWorkingSet = $sample.PeakWorkingSet64
                }
            }
            catch {
                if (-not $process.HasExited) {
                    throw
                }
            }
            Start-Sleep -Milliseconds 100
            $process.Refresh()
        }
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) {
            Get-Content -LiteralPath $stderr -ErrorAction SilentlyContinue
            throw "Benchmark run for $count files failed with exit code $($process.ExitCode)"
        }
        Write-Output "=== $count files ==="
        Get-Content -LiteralPath $stdout
        Write-Output ("peak_working_set_mib={0:N1}" -f ($peakWorkingSet / 1MB))
        Write-Output "ui_responsiveness=see max_progress_gap_ms (scan-progress delivery proxy; not a visual frame-time measurement)"
    }
    finally {
        Remove-Item -LiteralPath $stdout, $stderr -Force -ErrorAction SilentlyContinue
    }
}
