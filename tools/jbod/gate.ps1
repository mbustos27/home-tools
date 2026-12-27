# The gate every change passes before it is committed: format, clippy with warnings as errors, all tests.
#   .\gate.ps1            run everything
#   .\gate.ps1 -Quick     skip clippy
param([switch]$Quick)
$ErrorActionPreference = 'Continue'   # cargo prints progress on stderr, which PowerShell 5.1 would turn into an error: judge by exit codes instead
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\Programs\winlibs\mingw64\bin;" + $env:Path   # the GNU toolchain needs dlltool and gcc from WinLibs
Set-Location $PSScriptRoot
$failed = @()
function Step($name, [scriptblock]$body) {
    Write-Host "== $name" -ForegroundColor Cyan
    & $body
    if ($LASTEXITCODE -ne 0) { $script:failed += $name; Write-Host "FAILED: $name" -ForegroundColor Red }
}
Step 'cargo fmt --check' { cargo fmt --all -- --check }
if (-not $Quick) { Step 'cargo clippy' { cargo clippy --workspace --all-targets -- -D warnings } }
Step 'cargo test' { cargo test --workspace }
# The back room's logic runs under Godot without a window. A machine without Godot says so: it is not silently skipped.
$godot = Get-ChildItem (Join-Path $PSScriptRoot '..\tools') -Recurse -Filter 'Godot_v*_console.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
if ($godot) { Step 'crew3d logic (Godot)' { & $godot.FullName --headless --path (Join-Path $PSScriptRoot 'crew3d') --import | Out-Null; & $godot.FullName --headless --path (Join-Path $PSScriptRoot 'crew3d') --script res://tests/test_logic.gd | Tee-Object -Variable godotOut; if (($godotOut | Out-String) -match 'SCRIPT ERROR') { Write-Host 'a script error inside the tests: checks after it did not run' -ForegroundColor Red; $global:LASTEXITCODE = 1 } }
    Step 'crew3d smoke (Godot)' { & $godot.FullName --headless --path (Join-Path $PSScriptRoot 'crew3d') -- --smoke | Tee-Object -Variable smokeOut; $smokeText = $smokeOut | Out-String; if (($smokeText -notmatch 'smoke: ok') -or ($smokeText -match 'SCRIPT ERROR')) { Write-Host 'the room did not run through every rehearsal picture, card, prop and beat cleanly' -ForegroundColor Red; $global:LASTEXITCODE = 1 } else { $global:LASTEXITCODE = 0 } } }
else { Write-Host 'SKIPPED crew3d logic: Godot was not found under ..\tools' -ForegroundColor Yellow }
if ($failed.Count) { Write-Host ("GATE FAILED: " + ($failed -join ', ')) -ForegroundColor Red; exit 1 }
Write-Host 'GATE PASSED' -ForegroundColor Green
