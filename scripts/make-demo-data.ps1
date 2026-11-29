param([Parameter(Mandatory)][string]$Root)
# Generates a small synthetic profile for demos and screenshots. Contains no real user data.
$ErrorActionPreference = "Stop"
if (-not [IO.Path]::IsPathRooted($Root)) { throw "Root must be an absolute path." }
if (Test-Path -LiteralPath $Root) { throw "$Root already exists; refusing to overwrite." }

function New-Blob($path, [int]$mb, [int]$seed, [int]$ageDays) {
    New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
    $rng = [Random]::new($seed)
    $buf = New-Object byte[] (1MB)
    $fs = [IO.File]::Create($path)
    try { for ($i = 0; $i -lt $mb; $i++) { $rng.NextBytes($buf); $fs.Write($buf, 0, $buf.Length) } } finally { $fs.Dispose() }
    (Get-Item $path).LastWriteTime = (Get-Date).AddDays(-$ageDays)
}

$h = Join-Path $Root "home"
$local = Join-Path $h "AppData\Local"
New-Blob "$h\Videos\holiday-clip.mp4" 120 1 40
New-Blob "$h\Videos\screen-recording.mkv" 80 2 20
New-Blob "$h\Documents\thesis-draft.docx" 6 3 10
New-Blob "$h\Documents\budget.xlsx" 2 4 15
New-Blob "$h\Pictures\album\IMG_0001.jpg" 8 5 60
New-Blob "$h\Pictures\album\IMG_0001-copy.jpg" 8 5 60
New-Blob "$h\Pictures\backup\IMG_0001.jpg" 8 5 60
New-Blob "$h\Documents\archive\budget-2023.xlsx" 2 4 200
New-Blob "$h\Downloads\budget.xlsx" 2 4 30
New-Blob "$h\Documents\old\thesis-draft.docx" 6 3 90
New-Blob "$h\Pictures\album\IMG_0002.jpg" 5 8 50
New-Blob "$h\Pictures\backup\IMG_0002.jpg" 5 8 50
New-Blob "$h\Downloads\setup-toolbox-1.2.exe" 60 6 300
New-Blob "$h\Downloads\installer-old.msi" 40 7 400
foreach ($i in 1..6) {
    New-Blob "$h\Projects\webapp\node_modules\pkg$i\bundle.js" 10 (10 + $i) 90
    New-Blob "$h\Projects\rust-app\target\debug\deps\lib$i.rlib" 12 (30 + $i) 50
}
New-Blob "$h\Projects\webapp\src\main.ts" 1 50 5
foreach ($i in 1..5) { New-Blob "$local\Temp\setup$i.tmp" 6 (60 + $i) 20 }
foreach ($i in 1..5) { New-Blob "$local\Google\Chrome\User Data\Default\Cache\data_$i" 14 (70 + $i) 90 }
New-Blob "$local\NVIDIA\DXCache\shader_cache.bin" 30 80 120
New-Blob "$local\CrashDumps\app.exe.4242.dmp" 25 81 70
Write-Output "Demo profile created: $h"

