<#
.SYNOPSIS
    Stages a portable Windows distribution of WHIXPI with official MIT ONNX Runtime,
    SHA256SUMS.txt, and empty-PATH smoke tests.
.DESCRIPTION
    Windows PowerShell 5.1 compatible staging script. Copies whixpi-desktop.exe, whixpi.exe,
    official Microsoft MIT onnxruntime.dll (plus optional onnxruntime_providers_shared.dll
    and ORT license notices), an empty portable.flag, legal/readme documents, and
    README-PORTABLE.txt into -OutDir, computes deterministic SHA256SUMS.txt (UTF-8 without BOM,
    LF endings), and optionally validates the staged CLI (--version and doctor --json) inside
    a temporary directory with PATH cleared so MCP-style sibling DLL resolution is verified
    and -OutDir stays free of runtime logs or config artifacts.
.PARAMETER TargetDir
    Directory containing release binaries (whixpi.exe and whixpi-desktop.exe).
.PARAMETER OutDir
    Destination folder for the portable WHIXPI package.
.PARAMETER OrtRuntimeDir
    Optional directory containing pre-fetched official onnxruntime.dll, LICENSE, and optional
    onnxruntime_providers_shared.dll / ThirdPartyNotices.txt. When omitted, invokes
    packaging/scripts/fetch_ort_runtime.ps1 automatically.
.PARAMETER OrtCacheDir
    Cache directory passed to fetch_ort_runtime.ps1 when -OrtRuntimeDir is omitted.
.PARAMETER MinOrtDllBytes
    Minimum acceptable byte size for staged onnxruntime.dll (default: 1 MiB).
.PARAMETER SkipSmokeTest
    Skip executing staged whixpi.exe --version and doctor --json checks.
.PARAMETER CliExe
    Optional explicit path to whixpi.exe (overrides TargetDir\whixpi.exe).
.PARAMETER DesktopExe
    Optional explicit path to whixpi-desktop.exe (overrides TargetDir\whixpi-desktop.exe).
.PARAMETER RepoRoot
    Optional explicit path to the WHIXPI repository root (auto-detected from script location).
.PARAMETER CreateZip
    Optionally compress the staged portable directory into a ZIP archive.
.PARAMETER ZipPath
    Destination path for the ZIP archive when -CreateZip is specified.
#>
[CmdletBinding()]
param(
    [string]$TargetDir = "",
    [string]$OutDir = "",
    [string]$OrtRuntimeDir = "",
    [string]$OrtCacheDir = "",
    [long]$MinOrtDllBytes = 1048576,
    [switch]$SkipSmokeTest,
    [string]$CliExe = "",
    [string]$DesktopExe = "",
    [string]$RepoRoot = "",
    [switch]$CreateZip,
    [string]$ZipPath = "",
    [switch]$PreserveUserData,
    [switch]$ForceClean
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Resolve-RequiredFile {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Label
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Required $Label not found: $Path"
    }
    return (Resolve-Path -LiteralPath $Path).ProviderPath
}

function Get-RelativePosixPath {
    param(
        [Parameter(Mandatory = $true)][string]$BaseDir,
        [Parameter(Mandatory = $true)][string]$FullPath
    )
    $normalizedBase = [System.IO.Path]::GetFullPath($BaseDir).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
    $normalizedFull = [System.IO.Path]::GetFullPath($FullPath)
    if (-not $normalizedFull.StartsWith($normalizedBase, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Path '$normalizedFull' is outside staging directory '$normalizedBase'."
    }
    return $normalizedFull.Substring($normalizedBase.Length).Replace('\', '/')
}

$scriptsDir = Split-Path -Parent $MyInvocation.MyCommand.Path
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $packagingDir = Split-Path -Parent $scriptsDir
    $RepoRoot = Split-Path -Parent $packagingDir
}
$RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).ProviderPath

if ([string]::IsNullOrWhiteSpace($TargetDir)) {
    $envTarget = [System.Environment]::GetEnvironmentVariable("CARGO_TARGET_DIR", "Process")
    if (-not [string]::IsNullOrWhiteSpace($envTarget)) {
        $TargetDir = Join-Path $envTarget "release"
    } else {
        $TargetDir = Join-Path (Join-Path $RepoRoot "target") "release"
    }
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path (Join-Path $RepoRoot "dist") "WHIXPI-portable"
}
if ([string]::IsNullOrWhiteSpace($OrtCacheDir)) {
    $OrtCacheDir = Join-Path (Join-Path $RepoRoot "target") "runtime-cache"
}

if ([string]::IsNullOrWhiteSpace($CliExe)) {
    $CliExe = Join-Path $TargetDir "whixpi.exe"
}
if ([string]::IsNullOrWhiteSpace($DesktopExe)) {
    $DesktopExe = Join-Path $TargetDir "whixpi-desktop.exe"
}

$resolvedCli = Resolve-RequiredFile -Path $CliExe -Label "CLI binary (whixpi.exe)"
$resolvedDesktop = Resolve-RequiredFile -Path $DesktopExe -Label "Desktop binary (whixpi-desktop.exe)"

# Guard against shipping a desktop binary built without Tauri's `custom-protocol` feature
# (which would try to connect to http://localhost:5173 instead of serving embedded `dist/`).
$distAssetsDir = Join-Path (Join-Path (Join-Path (Join-Path $RepoRoot "apps") "whixpi-desktop") "dist") "assets"
if (Test-Path -LiteralPath $distAssetsDir -PathType Container) {
    $distJs = Get-ChildItem -LiteralPath $distAssetsDir -Filter "index-*.js" -File | Select-Object -First 1
    if ($null -ne $distJs) {
        $desktopAscii = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($resolvedDesktop))
        if (-not $desktopAscii.Contains($distJs.Name)) {
            throw "Desktop binary '$resolvedDesktop' does not contain embedded frontend asset '$($distJs.Name)'. Rebuild with: cargo build --release --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol"
        }
    }
}

# Resolve official Microsoft MIT ONNX Runtime DLL & notices.
if ([string]::IsNullOrWhiteSpace($OrtRuntimeDir)) {
    $fetchScript = Resolve-RequiredFile -Path (Join-Path $scriptsDir "fetch_ort_runtime.ps1") -Label "ORT fetch script (fetch_ort_runtime.ps1)"
    $OrtRuntimeDir = Join-Path $OrtCacheDir "ort-win-x64"
    & $fetchScript -CacheDir $OrtCacheDir -OutDir $OrtRuntimeDir -MinDllBytes $MinOrtDllBytes
}
$resolvedOrtDir = (Resolve-Path -LiteralPath $OrtRuntimeDir).ProviderPath
$resolvedOrtDll = Resolve-RequiredFile -Path (Join-Path $resolvedOrtDir "onnxruntime.dll") -Label "ONNX Runtime library (onnxruntime.dll)"
$ortDllItem = Get-Item -LiteralPath $resolvedOrtDll
if ($ortDllItem.Length -lt $MinOrtDllBytes) {
    throw "ONNX Runtime DLL '$resolvedOrtDll' is smaller than minimum size ($($ortDllItem.Length) < $MinOrtDllBytes bytes)."
}
$ortProductVersion = $ortDllItem.VersionInfo.ProductVersion
if ([string]::IsNullOrWhiteSpace($ortProductVersion)) {
    $ortProductVersion = $ortDllItem.VersionInfo.FileVersion
}
$resolvedOrtLicense = Resolve-RequiredFile -Path (Join-Path $resolvedOrtDir "LICENSE") -Label "ONNX Runtime license (LICENSE)"
$ortSharedDllCandidate = Join-Path $resolvedOrtDir "onnxruntime_providers_shared.dll"
$hasOrtSharedDll = Test-Path -LiteralPath $ortSharedDllCandidate -PathType Leaf
$ortNoticesCandidate = Join-Path $resolvedOrtDir "ThirdPartyNotices.txt"
$hasOrtNotices = Test-Path -LiteralPath $ortNoticesCandidate -PathType Leaf

$rootDocs = @(
    "LICENSE",
    "MODEL_LICENSES.md",
    "THIRD_PARTY_NOTICES.md",
    "NOTICE",
    "README.md"
)
$docSources = @()
foreach ($docName in $rootDocs) {
    $src = Resolve-RequiredFile -Path (Join-Path $RepoRoot $docName) -Label "repository document ($docName)"
    $docSources += @{ Source = $src; DestName = $docName }
}
$portableReadmeSrc = Resolve-RequiredFile `
    -Path (Join-Path (Join-Path (Join-Path $RepoRoot "packaging") "portable") "README-PORTABLE.txt") `
    -Label "portable readme (packaging/portable/README-PORTABLE.txt)"
$docSources += @{ Source = $portableReadmeSrc; DestName = "README-PORTABLE.txt" }

# Protect user-downloaded models/settings/logs/runtime in existing portable folders.
$hasUserData = (Test-Path -LiteralPath (Join-Path $OutDir "data") -PathType Container) -or
    (Test-Path -LiteralPath (Join-Path $OutDir "data\models") -PathType Container) -or
    (Test-Path -LiteralPath (Join-Path $OutDir "data\config") -PathType Container) -or
    (Test-Path -LiteralPath (Join-Path $OutDir "data\logs") -PathType Container) -or
    (Test-Path -LiteralPath (Join-Path $OutDir "bin") -PathType Container)
if ($PreserveUserData) {
    if (-not (Test-Path -LiteralPath $OutDir -PathType Container)) {
        New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
    }
    Write-Host "PreserveUserData enabled: keeping existing data/ and bin/ untouched inside '$OutDir'."
} else {
    if ($hasUserData -and -not $ForceClean) {
        throw "Refusing to wipe existing portable user data (data/ or bin/) in '$OutDir'. Re-run with -PreserveUserData to update binaries safely, or -ForceClean to wipe intentionally."
    }
    # Recreate output directory cleanly so stale artifacts never enter SHA256SUMS.txt.
    if (Test-Path -LiteralPath $OutDir) {
        Remove-Item -LiteralPath $OutDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
}
$resolvedOutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath

Copy-Item -LiteralPath $resolvedDesktop -Destination (Join-Path $resolvedOutDir "whixpi-desktop.exe") -Force
Copy-Item -LiteralPath $resolvedCli -Destination (Join-Path $resolvedOutDir "whixpi.exe") -Force
Copy-Item -LiteralPath $resolvedOrtDll -Destination (Join-Path $resolvedOutDir "onnxruntime.dll") -Force
if ($hasOrtSharedDll) {
    Copy-Item -LiteralPath $ortSharedDllCandidate -Destination (Join-Path $resolvedOutDir "onnxruntime_providers_shared.dll") -Force
}
Copy-Item -LiteralPath $resolvedOrtLicense -Destination (Join-Path $resolvedOutDir "ORT-LICENSE.txt") -Force
if ($hasOrtNotices) {
    Copy-Item -LiteralPath $ortNoticesCandidate -Destination (Join-Path $resolvedOutDir "ORT-ThirdPartyNotices.txt") -Force
}

# Empty portable.flag switches WHIXPI into side-by-side portable storage mode.
$portableFlagPath = Join-Path $resolvedOutDir "portable.flag"
[System.IO.File]::WriteAllBytes($portableFlagPath, [byte[]]@())

foreach ($entry in $docSources) {
    Copy-Item -LiteralPath $entry.Source -Destination (Join-Path $resolvedOutDir $entry.DestName) -Force
}

# Verify staged onnxruntime.dll presence and minimum size before hashing.
$stagedOrtDll = Join-Path $resolvedOutDir "onnxruntime.dll"
if (-not (Test-Path -LiteralPath $stagedOrtDll -PathType Leaf)) {
    throw "Verification failed: staged onnxruntime.dll missing at '$stagedOrtDll'."
}
$stagedOrtSize = (Get-Item -LiteralPath $stagedOrtDll).Length
if ($stagedOrtSize -lt $MinOrtDllBytes) {
    throw "Verification failed: staged onnxruntime.dll size $stagedOrtSize < $MinOrtDllBytes bytes."
}
$stagedOrtLicense = Join-Path $resolvedOutDir "ORT-LICENSE.txt"
if (-not (Test-Path -LiteralPath $stagedOrtLicense -PathType Leaf) -or (Get-Item -LiteralPath $stagedOrtLicense).Length -le 0) {
    throw "Verification failed: staged ORT-LICENSE.txt missing or empty."
}

# Build deterministic SHA256SUMS.txt (ordinal sort, relative POSIX paths, UTF-8 no BOM, LF).
# Exclude live portable user directories (data/, bin/) when updating in place with -PreserveUserData.
$stagedFiles = Get-ChildItem -LiteralPath $resolvedOutDir -Recurse -File |
    Where-Object {
        if ($_.Name -eq "SHA256SUMS.txt") { return $false }
        if ($PreserveUserData) {
            $relCheck = Get-RelativePosixPath -BaseDir $resolvedOutDir -FullPath $_.FullName
            if ($relCheck.StartsWith("data/", [System.StringComparison]::OrdinalIgnoreCase) -or
                $relCheck.StartsWith("bin/", [System.StringComparison]::OrdinalIgnoreCase)) {
                return $false
            }
        }
        return $true
    }

$entries = @()
foreach ($file in $stagedFiles) {
    $rel = Get-RelativePosixPath -BaseDir $resolvedOutDir -FullPath $file.FullName
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $entries += [PSCustomObject]@{
        RelativePath = $rel
        Hash         = $hash
    }
}

$sortedPaths = New-Object System.Collections.Generic.List[string]
$hashByPath = @{}
foreach ($e in $entries) {
    $sortedPaths.Add($e.RelativePath)
    $hashByPath[$e.RelativePath] = $e.Hash
}
$sortedPaths.Sort([System.StringComparer]::Ordinal)

$sumLines = New-Object System.Collections.Generic.List[string]
foreach ($relPath in $sortedPaths) {
    $sumLines.Add("$($hashByPath[$relPath])  $relPath")
}
$sumsPath = Join-Path $resolvedOutDir "SHA256SUMS.txt"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($sumsPath, (($sumLines -join "`n") + "`n"), $utf8NoBom)

if (-not $SkipSmokeTest) {
    $smokeDir = Join-Path ([System.IO.Path]::GetTempPath()) ("whixpi-portable-smoke-" + [System.Guid]::NewGuid().ToString("N"))
    $savedPath = [System.Environment]::GetEnvironmentVariable("PATH", "Process")
    $savedOrtDylib = [System.Environment]::GetEnvironmentVariable("ORT_DYLIB_PATH", "Process")
    try {
        New-Item -ItemType Directory -Path $smokeDir -Force | Out-Null
        $smokeCli = Join-Path $smokeDir "whixpi.exe"
        Copy-Item -LiteralPath (Join-Path $resolvedOutDir "whixpi.exe") -Destination $smokeCli -Force
        Copy-Item -LiteralPath $stagedOrtDll -Destination (Join-Path $smokeDir "onnxruntime.dll") -Force
        if ($hasOrtSharedDll) {
            Copy-Item -LiteralPath (Join-Path $resolvedOutDir "onnxruntime_providers_shared.dll") -Destination (Join-Path $smokeDir "onnxruntime_providers_shared.dll") -Force
        }
        [System.IO.File]::WriteAllBytes((Join-Path $smokeDir "portable.flag"), [byte[]]@())

        # Simulate isolated MCP-like environment: empty PATH and no ORT_DYLIB_PATH override.
        [System.Environment]::SetEnvironmentVariable("PATH", "", "Process")
        [System.Environment]::SetEnvironmentVariable("ORT_DYLIB_PATH", $null, "Process")

        $versionOut = & $smokeCli --version
        $versionExit = $LASTEXITCODE
        if ($versionExit -ne 0) {
            throw "Smoke test failed (PATH=''): whixpi.exe --version exited with code $versionExit."
        }
        $versionText = ($versionOut -join "`n").Trim()
        if ([string]::IsNullOrWhiteSpace($versionText) -or ($versionText -notmatch "whixpi")) {
            throw "Smoke test failed (PATH=''): unexpected --version output: '$versionText'."
        }

        $doctorOut = & $smokeCli doctor --json
        $doctorExit = $LASTEXITCODE
        if ($doctorExit -ne 0) {
            throw "Smoke test failed (PATH=''): whixpi.exe doctor --json exited with code $doctorExit."
        }
        $doctorRaw = ($doctorOut -join "`n").Trim()
        $doctorObj = $doctorRaw | ConvertFrom-Json
        if (-not $doctorObj.version) {
            throw "Smoke test failed (PATH=''): doctor --json output is missing 'version'."
        }
        if ($doctorObj.portable_mode -ne $true) {
            throw "Smoke test failed (PATH=''): expected portable_mode=true with portable.flag present, got '$($doctorObj.portable_mode)'."
        }
        if ($null -eq $doctorObj.security) {
            throw "Smoke test failed (PATH=''): doctor --json output is missing 'security'."
        }
        if ($doctorObj.security.mcp_enabled -ne $false) {
            throw "Smoke test failed (PATH=''): expected security.mcp_enabled=false by default, got '$($doctorObj.security.mcp_enabled)'."
        }
        if (-not ($doctorObj.PSObject.Properties.Name -contains "runtimes") -or $null -eq $doctorObj.runtimes) {
            throw "Smoke test failed (PATH=''): doctor --json output is missing 'runtimes'."
        }
        if (-not ($doctorObj.runtimes.PSObject.Properties.Name -contains "ort_dll_found") -or $doctorObj.runtimes.ort_dll_found -ne $true) {
            $gotOrtFound = if ($doctorObj.runtimes.PSObject.Properties.Name -contains "ort_dll_found") { $doctorObj.runtimes.ort_dll_found } else { "<missing>" }
            throw "Smoke test failed (PATH=''): expected runtimes.ort_dll_found=true with sibling onnxruntime.dll, got '$gotOrtFound'."
        }
        Write-Host "Smoke test PASSED (PATH='', ORT sibling verified): $versionText (portable_mode=$($doctorObj.portable_mode), mcp_enabled=$($doctorObj.security.mcp_enabled), ort_dll_found=$($doctorObj.runtimes.ort_dll_found), ort_version=$ortProductVersion, ort_bytes=$stagedOrtSize)"
    } finally {
        [System.Environment]::SetEnvironmentVariable("PATH", $savedPath, "Process")
        [System.Environment]::SetEnvironmentVariable("ORT_DYLIB_PATH", $savedOrtDylib, "Process")
        if (Test-Path -LiteralPath $smokeDir) {
            Remove-Item -LiteralPath $smokeDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
} else {
    Write-Host "Smoke test skipped (-SkipSmokeTest)."
}

if ($CreateZip) {
    if ($PreserveUserData) {
        throw "Cannot combine -CreateZip with -PreserveUserData (would risk bundling user data/models). Stage to a clean folder without -PreserveUserData for release ZIP builds."
    }
    if ([string]::IsNullOrWhiteSpace($ZipPath)) {
        $ZipPath = $resolvedOutDir.TrimEnd('\', '/') + ".zip"
    }
    $zipParent = Split-Path -Parent $ZipPath
    if (-not [string]::IsNullOrWhiteSpace($zipParent) -and -not (Test-Path -LiteralPath $zipParent)) {
        New-Item -ItemType Directory -Path $zipParent -Force | Out-Null
    }
    if (Test-Path -LiteralPath $ZipPath) {
        Remove-Item -LiteralPath $ZipPath -Force
    }
    Compress-Archive -Path (Join-Path $resolvedOutDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal -Force
    Write-Host "Created portable archive: $ZipPath"
}

Write-Host "Portable package staged at: $resolvedOutDir"
Write-Host "SHA256SUMS entries: $($sumLines.Count)"
