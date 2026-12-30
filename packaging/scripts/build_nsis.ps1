<#
.SYNOPSIS
    Builds the Windows NSIS installer for WHIXPI Desktop via Tauri with fail-closed preflight
    checks, temporary bundle.resources staging override, and deterministic SHA-256 manifest.
.DESCRIPTION
    Windows PowerShell 5.1 compatible script. Performs preflight validation of:
      - Repository legal files (LICENSE, THIRD_PARTY_NOTICES.md, NOTICE)
      - Required side resources (onnxruntime.dll, ORT-LICENSE.txt / LICENSE, whixpi.exe)
      - Tauri configuration (src-tauri/tauri.conf.json) NSIS settings
      - NSIS compiler (makensis.exe) availability
      - Tauri CLI runner (cargo-tauri or local npx tauri)
    Unless -PreflightOnly is specified, stages the required side resources into a temporary
    folder, invokes `tauri build --bundles nsis --config <temp_override.json>` so
    `tauri.conf.json` stays clean for daily `cargo test` while the NSIS installer ships
    whixpi.exe, onnxruntime.dll, and ORT-LICENSE.txt, and writes SHA256SUMS-NSIS.txt
    (UTF-8 no BOM, LF endings) next to the generated installer(s).
.PARAMETER DesktopAppDir
    Path to apps/whixpi-desktop (auto-detected from script location when omitted).
.PARAMETER RepoRoot
    Path to the WHIXPI repository root (auto-detected from script location when omitted).
.PARAMETER OrtRuntimeDir
    Directory containing official Microsoft MIT onnxruntime.dll and LICENSE (or ORT-LICENSE.txt).
.PARAMETER AutoFetchOrt
    Invoke fetch_ort_runtime.ps1 if OrtRuntimeDir is missing onnxruntime.dll.
.PARAMETER OrtCacheDir
    Cache directory passed to fetch_ort_runtime.ps1 when -AutoFetchOrt is set.
.PARAMETER MinOrtDllBytes
    Minimum acceptable byte size for onnxruntime.dll (default: 1 MiB).
.PARAMETER CliExe
    Optional explicit path to whixpi.exe (overrides <CargoTargetDir>\release\whixpi.exe).
.PARAMETER CargoTargetDir
    Cargo target directory to inspect for release\whixpi.exe and release\bundle\nsis outputs.
    Defaults to $env:CARGO_TARGET_DIR when set, else src-tauri\target.
.PARAMETER OutManifestPath
    Optional explicit destination path for SHA256SUMS-NSIS.txt.
.PARAMETER PreflightOnly
    Run all prerequisite checks and exit without building the installer (exits non-zero when
    required side resources are missing).
#>
[CmdletBinding()]
param(
    [string]$DesktopAppDir = "",
    [string]$RepoRoot = "",
    [string]$OrtRuntimeDir = "",
    [switch]$AutoFetchOrt,
    [string]$OrtCacheDir = "",
    [long]$MinOrtDllBytes = 1048576,
    [string]$CliExe = "",
    [string]$CargoTargetDir = "",
    [string]$OutManifestPath = "",
    [switch]$CreateUpdaterArtifacts,
    [string]$UpdaterPubkey = "",
    [switch]$PreflightOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$scriptsDir = Split-Path -Parent $MyInvocation.MyCommand.Path
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $packagingDir = Split-Path -Parent $scriptsDir
    $RepoRoot = Split-Path -Parent $packagingDir
}
$RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).ProviderPath

if ([string]::IsNullOrWhiteSpace($OrtCacheDir)) {
    $OrtCacheDir = Join-Path (Join-Path $RepoRoot "target") "runtime-cache"
}
if ([string]::IsNullOrWhiteSpace($OrtRuntimeDir)) {
    $OrtRuntimeDir = Join-Path $OrtCacheDir "ort-win-x64"
}

if ([string]::IsNullOrWhiteSpace($DesktopAppDir)) {
    $DesktopAppDir = Join-Path (Join-Path $RepoRoot "apps") "whixpi-desktop"
}
$DesktopAppDir = (Resolve-Path -LiteralPath $DesktopAppDir).ProviderPath
$srcTauriDir = Join-Path $DesktopAppDir "src-tauri"

if ([string]::IsNullOrWhiteSpace($CargoTargetDir)) {
    $envTarget = [System.Environment]::GetEnvironmentVariable("CARGO_TARGET_DIR", "Process")
    if (-not [string]::IsNullOrWhiteSpace($envTarget)) {
        $CargoTargetDir = $envTarget
    } else {
        $CargoTargetDir = Join-Path $srcTauriDir "target"
    }
}

if ([string]::IsNullOrWhiteSpace($CliExe)) {
    $CliExe = Join-Path (Join-Path $CargoTargetDir "release") "whixpi.exe"
}

function Assert-RequiredFile {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Label
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Preflight failed: required $Label not found: $Path"
    }
    return (Resolve-Path -LiteralPath $Path).ProviderPath
}

function Find-MakeNsis {
    $cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($null -ne $cmd) {
        return $cmd.Source
    }
    $candidates = @(
        "C:\Program Files (x86)\NSIS\makensis.exe",
        "C:\Program Files\NSIS\makensis.exe"
    )
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $candidates += (Join-Path (Join-Path (Join-Path $env:LOCALAPPDATA "tauri") "NSIS") "makensis.exe")
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $candidate
        }
    }
    return $null
}

Write-Host "=== WHIXPI NSIS Preflight ==="
Write-Host "RepoRoot:       $RepoRoot"
Write-Host "DesktopAppDir:  $DesktopAppDir"
Write-Host "CargoTargetDir: $CargoTargetDir"

# 1. License and notice checks.
$licensePath = Assert-RequiredFile -Path (Join-Path $RepoRoot "LICENSE") -Label "root LICENSE"
$null = Assert-RequiredFile -Path (Join-Path $RepoRoot "THIRD_PARTY_NOTICES.md") -Label "THIRD_PARTY_NOTICES.md"
$null = Assert-RequiredFile -Path (Join-Path $RepoRoot "NOTICE") -Label "NOTICE"
Write-Host "[OK] License files present (LICENSE=$licensePath)"

# 2. Fail-closed side resource checks: onnxruntime.dll, ORT-LICENSE.txt (or LICENSE), whixpi.exe.
$missingResources = New-Object System.Collections.Generic.List[string]
$resolvedOrtDll = $null
$ortVer = ""
$ortSize = 0
$ortDllPath = Join-Path $OrtRuntimeDir "onnxruntime.dll"
if (-not (Test-Path -LiteralPath $ortDllPath -PathType Leaf) -and $AutoFetchOrt) {
    $fetchScript = Assert-RequiredFile -Path (Join-Path $scriptsDir "fetch_ort_runtime.ps1") -Label "fetch_ort_runtime.ps1"
    & $fetchScript -CacheDir $OrtCacheDir -OutDir $OrtRuntimeDir -MinDllBytes $MinOrtDllBytes
}
if (-not (Test-Path -LiteralPath $ortDllPath -PathType Leaf)) {
    $missingResources.Add("onnxruntime.dll (not found at '$ortDllPath'; run fetch_ort_runtime.ps1 or pass -AutoFetchOrt)")
} else {
    $resolvedOrtDll = (Resolve-Path -LiteralPath $ortDllPath).ProviderPath
    $ortItem = Get-Item -LiteralPath $resolvedOrtDll
    $ortSize = $ortItem.Length
    if ($ortSize -lt $MinOrtDllBytes) {
        $missingResources.Add("onnxruntime.dll (size $ortSize < $MinOrtDllBytes bytes at '$resolvedOrtDll')")
    } else {
        $ortVer = $ortItem.VersionInfo.ProductVersion
        if ([string]::IsNullOrWhiteSpace($ortVer)) {
            $ortVer = $ortItem.VersionInfo.FileVersion
        }
        Write-Host "[OK] onnxruntime.dll verified: $resolvedOrtDll (version=$ortVer, bytes=$ortSize)"
    }
}

$resolvedOrtLicense = $null
$ortLicenseCandidates = @(
    (Join-Path $OrtRuntimeDir "LICENSE"),
    (Join-Path $OrtRuntimeDir "ORT-LICENSE.txt")
)
foreach ($cand in $ortLicenseCandidates) {
    if (Test-Path -LiteralPath $cand -PathType Leaf) {
        $licItem = Get-Item -LiteralPath $cand
        if ($licItem.Length -gt 0) {
            $resolvedOrtLicense = (Resolve-Path -LiteralPath $cand).ProviderPath
            break
        }
    }
}
if ($null -eq $resolvedOrtLicense) {
    $missingResources.Add("ORT-LICENSE.txt / LICENSE (missing or empty under '$OrtRuntimeDir')")
} else {
    Write-Host "[OK] ORT license verified: $resolvedOrtLicense"
}

$resolvedCliExe = $null
if (-not (Test-Path -LiteralPath $CliExe -PathType Leaf)) {
    $missingResources.Add("whixpi.exe (not found at '$CliExe'; build release CLI or pass -CliExe)")
} else {
    $cliItem = Get-Item -LiteralPath $CliExe
    if ($cliItem.Length -le 0) {
        $missingResources.Add("whixpi.exe (empty file at '$CliExe')")
    } else {
        $resolvedCliExe = (Resolve-Path -LiteralPath $CliExe).ProviderPath
        Write-Host "[OK] whixpi.exe verified: $resolvedCliExe (bytes=$($cliItem.Length))"
    }
}

$ortSharedDllCandidate = Join-Path $OrtRuntimeDir "onnxruntime_providers_shared.dll"
$hasOrtSharedDll = Test-Path -LiteralPath $ortSharedDllCandidate -PathType Leaf
$ortNoticesCandidate = Join-Path $OrtRuntimeDir "ThirdPartyNotices.txt"
$hasOrtNotices = Test-Path -LiteralPath $ortNoticesCandidate -PathType Leaf

# 3. Tauri config check.
$tauriConfPath = Assert-RequiredFile -Path (Join-Path $srcTauriDir "tauri.conf.json") -Label "src-tauri/tauri.conf.json"
$tauriConf = Get-Content -LiteralPath $tauriConfPath -Raw -Encoding UTF8 | ConvertFrom-Json
if ($null -eq $tauriConf.bundle -or -not ($tauriConf.bundle.targets -contains "nsis")) {
    throw "Preflight failed: tauri.conf.json bundle.targets does not include 'nsis'."
}
Write-Host "[OK] tauri.conf.json targets 'nsis' (whixpi.exe, onnxruntime.dll, and ORT-LICENSE.txt injected via temporary --config override)."

# 4. NSIS toolchain check.
$makeNsisPath = Find-MakeNsis
if ($null -ne $makeNsisPath) {
    Write-Host "[OK] NSIS compiler found: $makeNsisPath"
} else {
    Write-Host "[WARN] makensis.exe not found on PATH or standard install locations (Tauri may auto-download NSIS during build)."
}

# 5. Tauri CLI runner check.
$cargoTauri = Get-Command cargo-tauri.exe -ErrorAction SilentlyContinue
$npxCmd = Get-Command npx.cmd -ErrorAction SilentlyContinue
$buildMode = ""
if ($null -ne $cargoTauri) {
    $buildMode = "cargo-tauri"
    Write-Host "[OK] Tauri CLI found: $($cargoTauri.Source)"
} elseif ($null -ne $npxCmd) {
    $buildMode = "npx"
    Write-Host "[OK] npx runner found: $($npxCmd.Source)"
} else {
    if ($PreflightOnly -and $missingResources.Count -gt 0) {
        Write-Host "[FAIL] Missing required NSIS side resources:"
        foreach ($item in $missingResources) {
            Write-Host "  - $item"
        }
    }
    throw "Preflight failed: neither cargo-tauri nor npx.cmd was found on PATH."
}

if ($missingResources.Count -gt 0) {
    if ($PreflightOnly) {
        Write-Host "[FAIL] Missing required NSIS side resources:"
        foreach ($item in $missingResources) {
            Write-Host "  - $item"
        }
        exit 1
    }
    throw ("Preflight failed: missing required NSIS side resources: " + ($missingResources -join "; "))
}

if ($PreflightOnly) {
    Write-Host "Preflight completed (-PreflightOnly). All required side resources verified."
    exit 0
}

# 6. Stage required side resources and execute NSIS build with temporary --config override.
$tempRoot = [System.IO.Path]::GetTempPath()
$runId = [System.Guid]::NewGuid().ToString("N")
$stageDir = Join-Path $tempRoot ("whixpi-nsis-stage-" + $runId)
$tempOverridePath = Join-Path $tempRoot ("whixpi-nsis-override-" + $runId + ".json")

try {
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

    $stagedCli = Join-Path $stageDir "whixpi.exe"
    $stagedOrtDll = Join-Path $stageDir "onnxruntime.dll"
    $stagedOrtLicense = Join-Path $stageDir "ORT-LICENSE.txt"

    Copy-Item -LiteralPath $resolvedCliExe -Destination $stagedCli -Force
    Copy-Item -LiteralPath $resolvedOrtDll -Destination $stagedOrtDll -Force
    Copy-Item -LiteralPath $resolvedOrtLicense -Destination $stagedOrtLicense -Force

    if (-not (Test-Path -LiteralPath $stagedCli -PathType Leaf) -or (Get-Item -LiteralPath $stagedCli).Length -le 0) {
        throw "Staging failed: whixpi.exe missing or empty at '$stagedCli'."
    }
    if (-not (Test-Path -LiteralPath $stagedOrtDll -PathType Leaf) -or (Get-Item -LiteralPath $stagedOrtDll).Length -lt $MinOrtDllBytes) {
        throw "Staging failed: onnxruntime.dll missing or smaller than $MinOrtDllBytes bytes at '$stagedOrtDll'."
    }
    if (-not (Test-Path -LiteralPath $stagedOrtLicense -PathType Leaf) -or (Get-Item -LiteralPath $stagedOrtLicense).Length -le 0) {
        throw "Staging failed: ORT-LICENSE.txt missing or empty at '$stagedOrtLicense'."
    }

    $resourcesMap = [ordered]@{}
    $resourcesMap[$stagedCli.Replace('\', '/')] = "whixpi.exe"
    $resourcesMap[$stagedOrtDll.Replace('\', '/')] = "onnxruntime.dll"
    $resourcesMap[$stagedOrtLicense.Replace('\', '/')] = "ORT-LICENSE.txt"

    if ($hasOrtSharedDll) {
        $stagedOrtShared = Join-Path $stageDir "onnxruntime_providers_shared.dll"
        Copy-Item -LiteralPath $ortSharedDllCandidate -Destination $stagedOrtShared -Force
        $resourcesMap[$stagedOrtShared.Replace('\', '/')] = "onnxruntime_providers_shared.dll"
    }
    if ($hasOrtNotices) {
        $stagedOrtNotices = Join-Path $stageDir "ORT-ThirdPartyNotices.txt"
        Copy-Item -LiteralPath $ortNoticesCandidate -Destination $stagedOrtNotices -Force
        $resourcesMap[$stagedOrtNotices.Replace('\', '/')] = "ORT-ThirdPartyNotices.txt"
    }

    $bundleOverride = [ordered]@{
        resources = $resourcesMap
    }
    $overrideObj = [ordered]@{
        bundle = $bundleOverride
    }
    if ($CreateUpdaterArtifacts -and -not [string]::IsNullOrWhiteSpace($UpdaterPubkey)) {
        $bundleOverride["createUpdaterArtifacts"] = $true
        $overrideObj["plugins"] = [ordered]@{
            updater = [ordered]@{
                requireSignedVersion = $true
                allowDowngrades      = $false
                endpoints            = @()
                pubkey               = $UpdaterPubkey
            }
        }
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $overrideJson = $overrideObj | ConvertTo-Json -Depth 6
    [System.IO.File]::WriteAllText($tempOverridePath, $overrideJson, $utf8NoBom)

    Write-Host "=== Building NSIS Installer ($buildMode) ==="
    Write-Host "Staged side resources: $($resourcesMap.Count) files at $stageDir"
    Push-Location -LiteralPath $DesktopAppDir
    $savedCargoTargetDir = [System.Environment]::GetEnvironmentVariable("CARGO_TARGET_DIR", "Process")
    try {
        [System.Environment]::SetEnvironmentVariable("CARGO_TARGET_DIR", $CargoTargetDir, "Process")
        if ($buildMode -eq "cargo-tauri") {
            & cargo tauri build --bundles nsis --features custom-protocol --config $tempOverridePath
        } else {
            & npx.cmd --yes "@tauri-apps/cli@2" build --bundles nsis --features custom-protocol --config $tempOverridePath
        }
        if ($LASTEXITCODE -ne 0) {
            throw "Tauri NSIS build failed with exit code $LASTEXITCODE."
        }
    } finally {
        [System.Environment]::SetEnvironmentVariable("CARGO_TARGET_DIR", $savedCargoTargetDir, "Process")
        Pop-Location
    }

    # Guard against shipping a desktop binary built without embedded frontend assets.
    $builtDesktopExe = Join-Path (Join-Path $CargoTargetDir "release") "whixpi-desktop.exe"
    $distAssetsDir = Join-Path (Join-Path $DesktopAppDir "dist") "assets"
    if ((Test-Path -LiteralPath $builtDesktopExe -PathType Leaf) -and (Test-Path -LiteralPath $distAssetsDir -PathType Container)) {
        $distJs = Get-ChildItem -LiteralPath $distAssetsDir -Filter "index-*.js" -File | Select-Object -First 1
        if ($null -ne $distJs) {
            $desktopAscii = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($builtDesktopExe))
            if (-not $desktopAscii.Contains($distJs.Name)) {
                throw "Built desktop binary '$builtDesktopExe' is missing embedded frontend asset '$($distJs.Name)' (custom-protocol guard)."
            }
        }
    }
} finally {
    if (Test-Path -LiteralPath $tempOverridePath) {
        Remove-Item -LiteralPath $tempOverridePath -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $stageDir) {
        Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# 7. Locate NSIS installer outputs and write deterministic SHA-256 manifest.
$nsisOutDir = Join-Path (Join-Path (Join-Path $CargoTargetDir "release") "bundle") "nsis"
if (-not (Test-Path -LiteralPath $nsisOutDir -PathType Container)) {
    throw "NSIS output directory not found: $nsisOutDir"
}

$installers = @(Get-ChildItem -LiteralPath $nsisOutDir -Filter "*.exe" -File | Sort-Object Name)
if ($installers.Count -eq 0) {
    throw "No NSIS installer (*.exe) artifacts found under: $nsisOutDir"
}

$lines = New-Object System.Collections.Generic.List[string]
foreach ($inst in $installers) {
    $hash = (Get-FileHash -LiteralPath $inst.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $lines.Add("$hash  $($inst.Name)")
    Write-Host ("Installer: {0} | Size={1} bytes | SHA256={2}" -f $inst.FullName, $inst.Length, $hash)
}

if ([string]::IsNullOrWhiteSpace($OutManifestPath)) {
    $OutManifestPath = Join-Path $nsisOutDir "SHA256SUMS-NSIS.txt"
}
$manifestParent = Split-Path -Parent $OutManifestPath
if (-not [string]::IsNullOrWhiteSpace($manifestParent) -and -not (Test-Path -LiteralPath $manifestParent)) {
    New-Item -ItemType Directory -Path $manifestParent -Force | Out-Null
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($OutManifestPath, (($lines -join "`n") + "`n"), $utf8NoBom)
Write-Host "Wrote NSIS SHA-256 manifest: $OutManifestPath ($($lines.Count) entries)"
