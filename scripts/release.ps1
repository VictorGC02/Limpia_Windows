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
    $packageName = "LimpiaWindows-v$version-win64"
    Write-Host "=== Limpia Windows v$version — Pipeline de Release ===" -ForegroundColor Cyan

    if (-not $SkipChecks) {
        Write-Host '[1/6] Ejecutando cargo clippy (--all-targets -D warnings)...' -ForegroundColor Yellow
        cargo clippy --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "cargo clippy falló con código $LASTEXITCODE." }

        Write-Host '[2/6] Ejecutando cargo test...' -ForegroundColor Yellow
        cargo test
        if ($LASTEXITCODE -ne 0) { throw "cargo test falló con código $LASTEXITCODE." }
    } else {
        Write-Host '[1-2/6] Comprobaciones omitidas por -SkipChecks.' -ForegroundColor DarkYellow
    }

    Write-Host '[3/6] Compilando binario nativo x64 en modo release...' -ForegroundColor Yellow
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release falló con código $LASTEXITCODE." }

    $builtExe = Join-Path $repoRoot 'target\release\LimpiaWindows.exe'
    if (-not (Test-Path -LiteralPath $builtExe)) {
        throw "No se encontró el binario compilado en $builtExe."
    }

    # Validar documentación y módulos PawnIO firmados oficiales
    $readmes = @(Get-ChildItem -LiteralPath $repoRoot -Filter 'README*.md' -File | Sort-Object Name)
    if ($readmes.Count -eq 0) {
        throw 'No se encontró ningún archivo README*.md en la raíz del repositorio.'
    }
    $noticesPath = Join-Path $repoRoot 'THIRD_PARTY_NOTICES.txt'
    if (-not (Test-Path -LiteralPath $noticesPath)) {
        throw 'No se encontró THIRD_PARTY_NOTICES.txt en la raíz del repositorio.'
    }
    $modulesSrcDir = Join-Path $repoRoot 'assets\pawnio_modules'
    $requiredModules = @('IntelMSR.bin', 'AMDFamily17.bin', 'SmbusI801.bin', 'SmbusPIIX4.bin')
    foreach ($modFile in $requiredModules) {
        $modFull = Join-Path $modulesSrcDir $modFile
        if (-not (Test-Path -LiteralPath $modFull)) {
            throw "Falta el módulo PawnIO firmado requerido: $modFull"
        }
    }

    Write-Host "[4/6] Ensamblando carpeta distribuible dist\$packageName\..." -ForegroundColor Yellow
    $distRoot = Join-Path $repoRoot 'dist'
    $distDir = Join-Path $distRoot $packageName
    $distModulesDir = Join-Path $distDir 'modules'

    if (Test-Path -LiteralPath $distRoot) {
        Get-ChildItem -LiteralPath $distRoot -Directory -Filter 'LimpiaWindows-v*' |
            Remove-Item -Recurse -Force
    }
    New-Item -ItemType Directory -Path $distModulesDir -Force | Out-Null

    $distExe = Join-Path $distDir 'LimpiaWindows.exe'
    Copy-Item -LiteralPath $builtExe -Destination $distExe -Force

    foreach ($rm in $readmes) {
        Copy-Item -LiteralPath $rm.FullName -Destination (Join-Path $distDir $rm.Name) -Force
    }
    Copy-Item -LiteralPath $noticesPath -Destination (Join-Path $distDir 'THIRD_PARTY_NOTICES.txt') -Force
    foreach ($modFile in $requiredModules) {
        Copy-Item -LiteralPath (Join-Path $modulesSrcDir $modFile) -Destination (Join-Path $distModulesDir $modFile) -Force
    }

    # Actualizar también copia local de prueba en raíz (.exe y modules\ ignorados por .gitignore)
    $rootExe = Join-Path $repoRoot 'LimpiaWindows.exe'
    Copy-Item -LiteralPath $builtExe -Destination $rootExe -Force
    $rootModulesDir = Join-Path $repoRoot 'modules'
    New-Item -ItemType Directory -Path $rootModulesDir -Force | Out-Null
    foreach ($modFile in $requiredModules) {
        Copy-Item -LiteralPath (Join-Path $modulesSrcDir $modFile) -Destination (Join-Path $rootModulesDir $modFile) -Force
    }

    # Asegurar que no quedan artefactos de depuración junto al .exe raíz
    foreach ($ext in @('LimpiaWindows.pdb', 'LimpiaWindows.d')) {
        $junk = Join-Path $repoRoot $ext
        if (Test-Path -LiteralPath $junk) {
            Remove-Item -LiteralPath $junk -Force
        }
    }

    Write-Host "[5/6] Empaquetando ZIP portable $packageName.zip (preservando carpeta raíz)..." -ForegroundColor Yellow
    $zipName = "$packageName.zip"
    $zipPath = Join-Path $repoRoot $zipName
    # Eliminar automáticamente cualquier paquete .zip de versiones anteriores (y previa compilación)
    Get-ChildItem -LiteralPath $repoRoot -File -Filter 'LimpiaWindows-v*.zip' |
        Remove-Item -Force

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $distDir,
        $zipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $true
    )

    Write-Host '[6/6] Generando SHA256SUMS.txt...' -ForegroundColor Yellow
    $exeHash = (Get-FileHash -LiteralPath $distExe -Algorithm SHA256).Hash.ToLowerInvariant()
    $zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumsContent = "$exeHash  dist/$packageName/LimpiaWindows.exe`n$zipHash  $zipName`n"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText((Join-Path $repoRoot 'SHA256SUMS.txt'), $sumsContent, $utf8NoBom)

    if ($CleanTarget) {
        Write-Host '[Cleanup] Ejecutando cargo clean (-CleanTarget)...' -ForegroundColor Yellow
        cargo clean
        if ($LASTEXITCODE -ne 0) { throw "cargo clean falló con código $LASTEXITCODE." }
    }

    $exeSize = (Get-Item -LiteralPath $distExe).Length
    $zipSize = (Get-Item -LiteralPath $zipPath).Length
    Write-Host ''
    Write-Host "Release v$version generado correctamente:" -ForegroundColor Green
    Write-Host "  - Carpeta distribuible         : dist\$packageName\"
    Write-Host ("  - LimpiaWindows.exe            : {0:N0} bytes ({1:N2} MB)" -f $exeSize, ($exeSize / 1MB))
    Write-Host ("  - {0,-28} : {1:N0} bytes ({2:N2} MB)" -f $zipName, $zipSize, ($zipSize / 1MB))
    Write-Host "  - READMEs incluidos            : $(($readmes | ForEach-Object Name) -join ', ')"
    Write-Host "  - Módulos PawnIO incluidos     : $($requiredModules -join ', ')"
    Write-Host "  - SHA256SUMS.txt               : actualizado"
    Write-Host "  - SHA256 (exe)                 : $exeHash"
    Write-Host "  - SHA256 (zip)                 : $zipHash"
} finally {
    Pop-Location
}
