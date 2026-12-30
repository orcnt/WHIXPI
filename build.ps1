<#
.SYNOPSIS
    One-command Windows source builder for WHIXPI (Portable ZIP and/or NSIS Setup .exe).
.DESCRIPTION
    Windows PowerShell 5.1+ compatible build driver for open-source users and contributors.
    Verifies required build tools (Rust, Node.js, npm, MSVC C++ Build Tools), builds the
    Svelte 5 frontend, builds release whixpi.exe and whixpi-desktop.exe (--features custom-protocol),
    automatically downloads & SHA-256 verifies official Microsoft MIT onnxruntime.dll, and
    packages clean artifacts under dist/.

    AI models and the optional whisper.cpp GPU/CPU runner are downloaded on demand inside
    the app's Models tab (SHA-256 verified) and are never embedded into source builds.
.PARAMETER Target
    Package target to build: 'portable' (default), 'setup' (NSIS .exe), or 'all' (both).
.PARAMETER RunTests
    Run full workspace and src-tauri test suites before packaging.
.PARAMETER CleanFrontendInstall
    Force `npm ci` even if apps/whixpi-desktop/node_modules already exists.
.PARAMETER SkipSmokeTest
    Skip the isolated empty-PATH smoke test during portable staging.
.PARAMETER NoZip
    Stage dist/WHIXPI-portable/ without creating the .zip archive.
.PARAMETER PreserveUserData
    Keep existing data/ and bin/ inside an existing portable output folder (cannot be combined with ZIP creation).
.PARAMETER ForceClean
    Intentionally wipe an existing portable output folder even if it contains user data/ or bin/.
.PARAMETER PreflightOnly
    Check required developer tools and exit without compiling.
.PARAMETER CargoTargetDir
    Optional Cargo target directory (defaults to $env:CARGO_TARGET_DIR or <repo>/target).
.PARAMETER OutDir
    Optional destination folder for packaged outputs (defaults to <repo>/dist).
.PARAMETER OrtCacheDir
    Optional cache directory for official Microsoft MIT ONNX Runtime download.
.EXAMPLE
    .\build.ps1
    Builds a clean portable folder + ZIP under dist\.
.EXAMPLE
    .\build.ps1 -Target all -RunTests
    Runs tests and builds both Portable ZIP and Windows NSIS Setup installer under dist\.
#>
[CmdletBinding()]
param(
    [ValidateSet("portable", "setup", "all")]
    [string]$Target = "portable",
    [switch]$RunTests,
    [switch]$CleanFrontendInstall,
    [switch]$SkipSmokeTest,
    [switch]$NoZip,
    [switch]$PreserveUserData,
    [switch]$ForceClean,
    [switch]$PreflightOnly,
    [string]$CargoTargetDir = "",
    [string]$OutDir = "",
    [string]$OrtCacheDir = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path -LiteralPath (Split-Path -Parent $MyInvocation.MyCommand.Path)).ProviderPath
$desktopDir = Join-Path (Join-Path $repoRoot "apps") "whixpi-desktop"
$srcTauriManifest = Join-Path (Join-Path $desktopDir "src-tauri") "Cargo.toml"
$scriptsDir = Join-Path (Join-Path $repoRoot "packaging") "scripts"
$fetchOrtScript = Join-Path $scriptsDir "fetch_ort_runtime.ps1"
$buildPortableScript = Join-Path $scriptsDir "build_portable.ps1"
$buildNsisScript = Join-Path $scriptsDir "build_nsis.ps1"

if ([string]::IsNullOrWhiteSpace($CargoTargetDir)) {
    $envTarget = [System.Environment]::GetEnvironmentVariable("CARGO_TARGET_DIR", "Process")
    if (-not [string]::IsNullOrWhiteSpace($envTarget)) {
        $CargoTargetDir = $envTarget
    } else {
        $CargoTargetDir = Join-Path $repoRoot "target"
    }
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $repoRoot "dist"
}
if ([string]::IsNullOrWhiteSpace($OrtCacheDir)) {
    $OrtCacheDir = Join-Path $CargoTargetDir "runtime-cache"
}
$ortRuntimeDir = Join-Path $OrtCacheDir "ort-win-x64"

function Test-MsvcBuildTools {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
        $installPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
        if (-not [string]::IsNullOrWhiteSpace(($installPath -join "").Trim())) {
            return $true
        }
    }
    $linkCmds = @(Get-Command link.exe -All -ErrorAction SilentlyContinue)
    foreach ($cmd in $linkCmds) {
        if ([string]::IsNullOrWhiteSpace($cmd.Source)) { continue }
        # Ignore GNU coreutils link.exe bundled with Git for Windows / MSYS2.
        if ($cmd.Source -match "(?i)(\\Git\\|\\msys64\\|\\cygwin|\\usr\\bin\\)") {
            continue
        }
        $helpOut = (& $cmd.Source /? 2>&1) -join "`n"
        if ($helpOut -match "Microsoft.*Incremental Linker") {
            return $true
        }
    }
    return $false
}

Write-Host "============================================================"
Write-Host "  WHIXPI Source Builder (MIT / Zero-Telemetry)"
Write-Host "============================================================"
Write-Host "Target:         $Target"
Write-Host "RepoRoot:       $repoRoot"
Write-Host "CargoTargetDir: $CargoTargetDir"
Write-Host "OutDir:         $OutDir"
Write-Host ""

# 1. Prerequisite checks with actionable TR + EN guidance.
$missingTools = New-Object System.Collections.Generic.List[string]

$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
if ($null -eq $cargoCmd) {
    $missingTools.Add("Rust / Cargo (1.101+) -> https://rustup.rs/")
} else {
    $rustcVer = (& rustc --version 2>$null) -join ""
    Write-Host "[OK] $rustcVer"
}

$nodeCmd = Get-Command node -ErrorAction SilentlyContinue
$npmCmd = Get-Command npm.cmd -ErrorAction SilentlyContinue
if ($null -eq $nodeCmd -or $null -eq $npmCmd) {
    $missingTools.Add("Node.js 22+ & npm -> https://nodejs.org/")
} else {
    $nodeVer = (& node --version 2>$null) -join ""
    Write-Host "[OK] Node.js $nodeVer"
}

if (Test-MsvcBuildTools) {
    Write-Host "[OK] Visual Studio C++ Build Tools (MSVC) detected"
} else {
    $missingTools.Add("Visual Studio 2022 Build Tools (Desktop development with C++) -> https://visualstudio.microsoft.com/visual-cpp-build-tools/")
}

if ($missingTools.Count -gt 0) {
    Write-Host ""
    Write-Host "[ERROR] Eksik gelistirici araclari / Missing build prerequisites:" -ForegroundColor Red
    foreach ($tool in $missingTools) {
        Write-Host "  - $tool" -ForegroundColor Yellow
    }
    Write-Host ""
    Write-Host "Yukaridaki araclari kurup terminali yeniden baslattiktan sonra bu betigi tekrar calistirin."
    Write-Host "Install the prerequisites above, restart your terminal, and re-run this script."
    exit 1
}

if ($PreflightOnly) {
    Write-Host ""
    Write-Host "Preflight PASSED (-PreflightOnly). Ready to build target '$Target'." -ForegroundColor Green
    exit 0
}

$savedCargoTarget = [System.Environment]::GetEnvironmentVariable("CARGO_TARGET_DIR", "Process")
try {
    [System.Environment]::SetEnvironmentVariable("CARGO_TARGET_DIR", $CargoTargetDir, "Process")

    # 2. Fetch & SHA-256 verify official Microsoft MIT ONNX Runtime DLL.
    Write-Host ""
    Write-Host "=== [1/5] Fetching official Microsoft MIT ONNX Runtime (SHA-256 verified) ==="
    & $fetchOrtScript -CacheDir $OrtCacheDir -OutDir $ortRuntimeDir
    if ($LASTEXITCODE -ne 0) {
        throw "fetch_ort_runtime.ps1 failed with exit code $LASTEXITCODE."
    }

    # 3. Build Svelte 5 frontend bundle.
    Write-Host ""
    Write-Host "=== [2/5] Building desktop frontend (apps/whixpi-desktop) ==="
    Push-Location -LiteralPath $desktopDir
    try {
        $nodeModulesDir = Join-Path $desktopDir "node_modules"
        if ($CleanFrontendInstall -or -not (Test-Path -LiteralPath $nodeModulesDir -PathType Container)) {
            Write-Host "Installing frontend dependencies (npm ci)..."
            & npm.cmd ci
            if ($LASTEXITCODE -ne 0) { throw "npm ci failed with exit code $LASTEXITCODE." }
        }
        & npm.cmd run check
        if ($LASTEXITCODE -ne 0) { throw "npm run check failed with exit code $LASTEXITCODE." }
        & npm.cmd run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed with exit code $LASTEXITCODE." }
    } finally {
        Pop-Location
    }

    # 4. Optional workspace & Tauri test suites.
    if ($RunTests) {
        Write-Host ""
        Write-Host "=== [Optional] Running Rust & Tauri tests ==="
        Push-Location -LiteralPath $repoRoot
        try {
            & cargo test --workspace --locked
            if ($LASTEXITCODE -ne 0) { throw "cargo test --workspace failed with exit code $LASTEXITCODE." }
            & cargo test --manifest-path $srcTauriManifest --locked
            if ($LASTEXITCODE -ne 0) { throw "cargo test (src-tauri) failed with exit code $LASTEXITCODE." }
        } finally {
            Pop-Location
        }
    }

    # 5. Build release CLI engine (whixpi.exe).
    Write-Host ""
    Write-Host "=== [3/5] Building whixpi.exe (--release) ==="
    Push-Location -LiteralPath $repoRoot
    try {
        & cargo build --release --locked -p whixpi-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build -p whixpi-cli failed with exit code $LASTEXITCODE." }
    } finally {
        Pop-Location
    }
    $cliExe = Join-Path (Join-Path $CargoTargetDir "release") "whixpi.exe"

    if (-not (Test-Path -LiteralPath $OutDir)) {
        New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
    }
    $resolvedOutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath

    # 6. Build Portable package if requested.
    if ($Target -eq "portable" -or $Target -eq "all") {
        Write-Host ""
        Write-Host "=== [4/5] Building whixpi-desktop.exe (--features custom-protocol) & staging Portable ==="
        Push-Location -LiteralPath $repoRoot
        try {
            & cargo build --release --locked --manifest-path $srcTauriManifest --features custom-protocol
            if ($LASTEXITCODE -ne 0) { throw "cargo build (whixpi-desktop) failed with exit code $LASTEXITCODE." }
        } finally {
            Pop-Location
        }

        $portableDir = Join-Path $resolvedOutDir "WHIXPI-portable"
        $portableZip = Join-Path $resolvedOutDir "WHIXPI-portable.zip"
        $portableArgs = @{
            RepoRoot      = $repoRoot
            TargetDir     = (Join-Path $CargoTargetDir "release")
            OutDir        = $portableDir
            OrtRuntimeDir = $ortRuntimeDir
            OrtCacheDir   = $OrtCacheDir
        }
        if ($PreserveUserData) {
            $portableArgs["PreserveUserData"] = $true
        } elseif ($ForceClean) {
            $portableArgs["ForceClean"] = $true
        }
        if ($SkipSmokeTest) {
            $portableArgs["SkipSmokeTest"] = $true
        }
        if (-not $NoZip -and -not $PreserveUserData) {
            $portableArgs["CreateZip"] = $true
            $portableArgs["ZipPath"] = $portableZip
        }
        & $buildPortableScript @portableArgs
        if ($LASTEXITCODE -ne 0) { throw "build_portable.ps1 failed with exit code $LASTEXITCODE." }
    } else {
        Write-Host ""
        Write-Host "=== [4/5] Skipping Portable target (Target=$Target) ==="
    }

    # 7. Build Windows NSIS Setup installer if requested.
    if ($Target -eq "setup" -or $Target -eq "all") {
        Write-Host ""
        Write-Host "=== [5/5] Building Windows NSIS Setup installer ==="
        $nsisManifestOut = Join-Path $resolvedOutDir "SHA256SUMS-NSIS.txt"
        & $buildNsisScript `
            -RepoRoot $repoRoot `
            -DesktopAppDir $desktopDir `
            -CliExe $cliExe `
            -CargoTargetDir $CargoTargetDir `
            -OrtRuntimeDir $ortRuntimeDir `
            -OrtCacheDir $OrtCacheDir `
            -OutManifestPath $nsisManifestOut
        if ($LASTEXITCODE -ne 0) { throw "build_nsis.ps1 failed with exit code $LASTEXITCODE." }

        $nsisBundleDir = Join-Path (Join-Path (Join-Path $CargoTargetDir "release") "bundle") "nsis"
        $installers = Get-ChildItem -LiteralPath $nsisBundleDir -Filter "*.exe" -File
        foreach ($inst in $installers) {
            Copy-Item -LiteralPath $inst.FullName -Destination (Join-Path $resolvedOutDir $inst.Name) -Force
            Write-Host "Copied Setup installer to: $(Join-Path $resolvedOutDir $inst.Name)"
        }
    } else {
        Write-Host ""
        Write-Host "=== [5/5] Skipping Setup target (Target=$Target) ==="
    }

    Write-Host ""
    Write-Host "============================================================" -ForegroundColor Green
    Write-Host "  BUILD COMPLETED SUCCESSFULLY!" -ForegroundColor Green
    Write-Host "  Output folder: $resolvedOutDir"
    Write-Host "  Open whixpi-desktop.exe -> Models tab to download AI models."
    Write-Host "============================================================" -ForegroundColor Green
} finally {
    [System.Environment]::SetEnvironmentVariable("CARGO_TARGET_DIR", $savedCargoTarget, "Process")
}
