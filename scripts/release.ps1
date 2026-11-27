[CmdletBinding()]
param(
    [switch]$CleanTarget,
    [switch]$SkipChecks
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $repoRoot
try {
    # Leer versión desde Cargo.toml
    $cargoToml = Get-Content -LiteralPath (Join-Path $repoRoot 'Cargo.toml') -Raw -Encoding UTF8
    $verMatch = [regex]::Match($cargoToml, '(?m)^\s*version\s*=\s*"([^"]+)"')
    if (-not $verMatch.Success) {
        throw 'No se pudo determinar la versión en Cargo.toml.'
    }
    $version = $verMatch.Groups[1].Value
    Write-Host "=== Limpia Windows v$version — Pipeline de Release ===" -ForegroundColor Cyan

    if (-not $SkipChecks) {
        Write-Host '[1/5] Ejecutando cargo clippy (--all-targets -D warnings)...' -ForegroundColor Yellow
        cargo clippy --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "cargo clippy falló con código $LASTEXITCODE." }

        Write-Host '[2/5] Ejecutando cargo test...' -ForegroundColor Yellow
        cargo test
        if ($LASTEXITCODE -ne 0) { throw "cargo test falló con código $LASTEXITCODE." }
    } else {
        Write-Host '[1-2/5] Comprobaciones omitidas por -SkipChecks.' -ForegroundColor DarkYellow
    }

    Write-Host '[3/5] Compilando binario nativo x64 en modo release...' -ForegroundColor Yellow
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release falló con código $LASTEXITCODE." }

    $builtExe = Join-Path $repoRoot 'target\release\LimpiaWindows.exe'
    if (-not (Test-Path -LiteralPath $builtExe)) {
        throw "No se encontró el binario compilado en $builtExe."
    }

    $rootExe = Join-Path $repoRoot 'LimpiaWindows.exe'
    Copy-Item -LiteralPath $builtExe -Destination $rootExe -Force

    # Asegurar que no quedan artefactos de depuración junto al .exe raíz
    foreach ($ext in @('LimpiaWindows.pdb', 'LimpiaWindows.d')) {
        $junk = Join-Path $repoRoot $ext
        if (Test-Path -LiteralPath $junk) {
            Remove-Item -LiteralPath $junk -Force
        }
    }

    $readmePath = Join-Path $repoRoot 'README.md'
    if (-not (Test-Path -LiteralPath $readmePath)) {
        throw 'No se encontró README.md en la raíz del repositorio.'
    }

    Write-Host "[4/5] Empaquetando ZIP portable LimpiaWindows-v$version-win64.zip..." -ForegroundColor Yellow
    $zipName = "LimpiaWindows-v$version-win64.zip"
    $zipPath = Join-Path $repoRoot $zipName
    if (Test-Path -LiteralPath $zipPath) {
        Remove-Item -LiteralPath $zipPath -Force
    }

    $stagingDir = Join-Path ([System.IO.Path]::GetTempPath()) ("LimpiaWindows_stage_" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stagingDir -Force | Out-Null
    try {
        Copy-Item -LiteralPath $rootExe -Destination (Join-Path $stagingDir 'LimpiaWindows.exe') -Force
        Copy-Item -LiteralPath $readmePath -Destination (Join-Path $stagingDir 'README.md') -Force

        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::CreateFromDirectory(
            $stagingDir,
            $zipPath,
            [System.IO.Compression.CompressionLevel]::Optimal,
            $false
        )
    } finally {
        if (Test-Path -LiteralPath $stagingDir) {
            Remove-Item -LiteralPath $stagingDir -Recurse -Force
        }
    }

    Write-Host '[5/5] Generando SHA256SUMS.txt...' -ForegroundColor Yellow
    $exeHash = (Get-FileHash -LiteralPath $rootExe -Algorithm SHA256).Hash.ToLowerInvariant()
    $zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumsContent = "$exeHash  LimpiaWindows.exe`n$zipHash  $zipName`n"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText((Join-Path $repoRoot 'SHA256SUMS.txt'), $sumsContent, $utf8NoBom)

    if ($CleanTarget) {
        Write-Host '[Cleanup] Ejecutando cargo clean (-CleanTarget)...' -ForegroundColor Yellow
        cargo clean
        if ($LASTEXITCODE -ne 0) { throw "cargo clean falló con código $LASTEXITCODE." }
    }

    $exeSize = (Get-Item -LiteralPath $rootExe).Length
    $zipSize = (Get-Item -LiteralPath $zipPath).Length
    Write-Host ''
    Write-Host "Release v$version generado correctamente:" -ForegroundColor Green
    Write-Host ("  - LimpiaWindows.exe            : {0:N0} bytes ({1:N2} MB)" -f $exeSize, ($exeSize / 1MB))
    Write-Host ("  - {0,-28} : {1:N0} bytes ({2:N2} MB)" -f $zipName, $zipSize, ($zipSize / 1MB))
    Write-Host "  - SHA256SUMS.txt               : actualizado"
    Write-Host "  - SHA256 (exe)                 : $exeHash"
    Write-Host "  - SHA256 (zip)                 : $zipHash"
} finally {
    Pop-Location
}
