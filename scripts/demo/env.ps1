# Dot-source before recording demos. Points the app at a synthetic profile.
param([string]$Demo = "C:\demo", [string]$Bin = (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) "target\release"))
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$OutputEncoding = [Text.UTF8Encoding]::new($false)
chcp 65001 | Out-Null
Remove-Item Env:NO_COLOR -ErrorAction SilentlyContinue; $env:COLORTERM = "truecolor"
$env:TREE_ANALYZER_HOME = "C:\demo\home"
$env:TEMP = "C:\demo\home\AppData\Local\Temp"; $env:TMP = $env:TEMP
$env:PATH = "$Bin;" + $env:PATH
function prompt { '$ ' }
Set-Location C:\demo
Clear-Host

