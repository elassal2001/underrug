$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $PSScriptRoot
Set-Location $ProjectRoot

$env:PATH = "$env:USERPROFILE\.cargo\bin;" + $env:PATH

Write-Host "1/3 Building release binary (--features store-msix)..." -ForegroundColor Cyan
cargo build --release --features store-msix
if ($LASTEXITCODE -ne 0) { throw "Cargo build failed" }

$StageDir = Join-Path $ProjectRoot "target\msix_stage"
$OutDir = Join-Path $ProjectRoot "target\msix"
if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
New-Item -ItemType Directory -Path "$StageDir\assets\msix" -Force | Out-Null
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null

Copy-Item "$ProjectRoot\target\release\under_the_rug_rs.exe" "$StageDir\under_the_rug_rs.exe" -Force
Copy-Item "$ProjectRoot\AppxManifest.xml" "$StageDir\AppxManifest.xml" -Force
Copy-Item "$ProjectRoot\assets\msix\StoreLogo.png" "$StageDir\assets\msix\StoreLogo.png" -Force
Copy-Item "$ProjectRoot\assets\msix\Square44x44Logo.png" "$StageDir\assets\msix\Square44x44Logo.png" -Force
Copy-Item "$ProjectRoot\assets\msix\Square150x150Logo.png" "$StageDir\assets\msix\Square150x150Logo.png" -Force
Copy-Item "$ProjectRoot\assets\msix\Wide310x150Logo.png" "$StageDir\assets\msix\Wide310x150Logo.png" -Force

$MakeAppx = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Filter "makeappx.exe" -Recurse -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "\\x64\\makeappx\.exe$" } |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName

if (-not $MakeAppx) { throw "makeappx.exe (x64) not found in Windows Kits 10" }

$MsixOut = Join-Path $OutDir "under_the_rug_1.0.0.0_x64.msix"
if (Test-Path $MsixOut) { Remove-Item $MsixOut -Force }

Write-Host "2/3 Packing MSIX with $MakeAppx..." -ForegroundColor Cyan
& $MakeAppx pack /d $StageDir /p $MsixOut /o
if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed" }

Write-Host "3/3 Done! MSIX created at: $MsixOut" -ForegroundColor Green
Get-Item $MsixOut | Select-Object FullName, Length
