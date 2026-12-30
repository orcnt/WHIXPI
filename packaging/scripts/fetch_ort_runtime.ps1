<#
.SYNOPSIS
    Downloads, SHA-256 verifies, and extracts the official Microsoft ONNX Runtime (MIT)
    Windows x64 dynamic library for WHIXPI packaging.
.DESCRIPTION
    Windows PowerShell 5.1 compatible script. Downloads the pinned official Microsoft
    release archive from GitHub (or reuses a verified local cache), enforces strict
    SHA-256 verification (fail-closed: deletes .part and exits non-zero on mismatch),
    and extracts ONLY:
      - onnxruntime.dll
      - onnxruntime_providers_shared.dll (if present in the archive)
      - LICENSE
      - ThirdPartyNotices.txt
.PARAMETER Version
    ONNX Runtime release version to fetch. Defaults to pinned "1.31.1" matching
    ort-sys 2.0.0-rc.15 (ONNX Runtime 1.31 bindings).
.PARAMETER ExpectedSha256
    Pinned SHA-256 digest of onnxruntime-win-x64-<Version>.zip (lowercase or uppercase hex).
.PARAMETER CacheDir
    Directory where the verified release zip archive is cached.
.PARAMETER OutDir
    Destination directory for extracted runtime DLLs and license notices.
.PARAMETER MinDllBytes
    Minimum acceptable byte size for extracted onnxruntime.dll.
.PARAMETER Force
    Re-extract files into OutDir even if they already exist (still SHA-256 verified).
#>
[CmdletBinding()]
param(
    [string]$Version = "1.31.1",
    [string]$ExpectedSha256 = "5869e26bb25314375f2d5ef1877e3ea06b1543d6c710e6e4a1ec2f7177ab4b2c",
    [string]$CacheDir = "",
    [string]$OutDir = "",
    [long]$MinDllBytes = 1048576,
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$scriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent (Split-Path -Parent $scriptRoot)
if ([string]::IsNullOrWhiteSpace($CacheDir)) {
    $CacheDir = Join-Path (Join-Path $repoRoot "target") "runtime-cache"
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $CacheDir "ort-win-x64"
}

# Ensure TLS 1.2 for GitHub HTTPS downloads under Windows PowerShell 5.1.
[System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12 -bor [System.Net.ServicePointManager]::SecurityProtocol

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Invalid ONNX Runtime version format '$Version'. Expected semantic version X.Y.Z."
}

$normalizedExpected = $ExpectedSha256.Trim().ToLowerInvariant()
if ($normalizedExpected -notmatch '^[0-9a-f]{64}$') {
    throw "Invalid ExpectedSha256 '$ExpectedSha256'. Expected 64 hexadecimal characters."
}

$archiveName = "onnxruntime-win-x64-$Version.zip"
$downloadUrl = "https://github.com/microsoft/onnxruntime/releases/download/v$Version/$archiveName"

if (-not (Test-Path -LiteralPath $CacheDir)) {
    New-Item -ItemType Directory -Path $CacheDir -Force | Out-Null
}
if (-not (Test-Path -LiteralPath $OutDir)) {
    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
}

$resolvedCacheDir = (Resolve-Path -LiteralPath $CacheDir).ProviderPath
$resolvedOutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$zipPath = Join-Path $resolvedCacheDir $archiveName
$partPath = "$zipPath.part"

function Get-Sha256Lower {
    param([Parameter(Mandatory = $true)][string]$FilePath)
    return (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Extract-ZipEntryExact {
    param(
        [Parameter(Mandatory = $true)]$Entry,
        [Parameter(Mandatory = $true)][string]$DestinationPath
    )
    $inStream = $null
    $outStream = $null
    try {
        $inStream = $Entry.Open()
        $outStream = [System.IO.File]::Open($DestinationPath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)
        $inStream.CopyTo($outStream)
    } finally {
        if ($null -ne $outStream) { $outStream.Dispose() }
        if ($null -ne $inStream) { $inStream.Dispose() }
    }
}

# 1. Obtain and strictly verify the archive.
if (Test-Path -LiteralPath $zipPath -PathType Leaf) {
    $cachedHash = Get-Sha256Lower -FilePath $zipPath
    if ($cachedHash -ne $normalizedExpected) {
        throw "SHA-256 mismatch for cached archive '$zipPath'. Expected: $normalizedExpected, Actual: $cachedHash. Refusing to use untrusted cache file."
    }
    Write-Host "Using verified cached archive: $zipPath (sha256=$cachedHash)"
} else {
    if (Test-Path -LiteralPath $partPath) {
        Remove-Item -LiteralPath $partPath -Force
    }
    Write-Host "Downloading official Microsoft ONNX Runtime v$Version from:"
    Write-Host "  $downloadUrl"
    $prevProgress = $ProgressPreference
    try {
        $ProgressPreference = "SilentlyContinue"
        Invoke-WebRequest -Uri $downloadUrl -OutFile $partPath -UseBasicParsing -MaximumRedirection 10
    } catch {
        if (Test-Path -LiteralPath $partPath) {
            Remove-Item -LiteralPath $partPath -Force -ErrorAction SilentlyContinue
        }
        throw "Failed to download '$downloadUrl': $($_.Exception.Message)"
    } finally {
        $ProgressPreference = $prevProgress
    }

    if (-not (Test-Path -LiteralPath $partPath -PathType Leaf)) {
        throw "Download completed without creating expected file '$partPath'."
    }

    $actualHash = Get-Sha256Lower -FilePath $partPath
    if ($actualHash -ne $normalizedExpected) {
        Remove-Item -LiteralPath $partPath -Force -ErrorAction SilentlyContinue
        throw "SHA-256 verification FAILED for '$archiveName'. Expected: $normalizedExpected, Actual: $actualHash. Deleted partial download."
    }

    Move-Item -LiteralPath $partPath -Destination $zipPath -Force
    Write-Host "Verified archive SHA-256: $actualHash"
}

# 2. Extract only allowlisted files without zip-slip risk.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$topPrefix = "onnxruntime-win-x64-$Version/"
$allowList = @(
    @{ EntryRel = "lib/onnxruntime.dll"; DestName = "onnxruntime.dll"; Required = $true },
    @{ EntryRel = "lib/onnxruntime_providers_shared.dll"; DestName = "onnxruntime_providers_shared.dll"; Required = $false },
    @{ EntryRel = "LICENSE"; DestName = "LICENSE"; Required = $true },
    @{ EntryRel = "ThirdPartyNotices.txt"; DestName = "ThirdPartyNotices.txt"; Required = $true }
)

$extracted = @()
$zip = $null
try {
    $zip = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
    foreach ($spec in $allowList) {
        $destPath = Join-Path $resolvedOutDir $spec.DestName
        $expectedEntryName = $topPrefix + $spec.EntryRel
        $entry = $zip.Entries | Where-Object { $_.FullName -eq $expectedEntryName } | Select-Object -First 1

        if ($null -eq $entry) {
            if ($spec.Required) {
                throw "Required archive entry '$expectedEntryName' not found in '$zipPath'."
            }
            Write-Host "Optional entry not present in archive: $expectedEntryName"
            continue
        }

        if ($Force -or -not (Test-Path -LiteralPath $destPath -PathType Leaf)) {
            Extract-ZipEntryExact -Entry $entry -DestinationPath $destPath
            Write-Host "Extracted: $($spec.DestName)"
        } else {
            Write-Host "Already extracted: $($spec.DestName)"
        }
        $extracted += $destPath
    }
} finally {
    if ($null -ne $zip) { $zip.Dispose() }
}

# 3. Validate extracted onnxruntime.dll size and version metadata.
$dllPath = Join-Path $resolvedOutDir "onnxruntime.dll"
if (-not (Test-Path -LiteralPath $dllPath -PathType Leaf)) {
    throw "Extracted onnxruntime.dll missing at '$dllPath'."
}
$dllItem = Get-Item -LiteralPath $dllPath
if ($dllItem.Length -lt $MinDllBytes) {
    throw "Extracted onnxruntime.dll is unexpectedly small ($($dllItem.Length) bytes < $MinDllBytes bytes)."
}

$dllVersion = $dllItem.VersionInfo.ProductVersion
if ([string]::IsNullOrWhiteSpace($dllVersion)) {
    $dllVersion = $dllItem.VersionInfo.FileVersion
}
if (-not $dllVersion.StartsWith($Version, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "Extracted onnxruntime.dll version mismatch. Expected prefix '$Version', got '$dllVersion'."
}

$dllHash = Get-Sha256Lower -FilePath $dllPath
Write-Host ("ONNX Runtime ready: {0} | ProductVersion={1} | Size={2} bytes | SHA256={3}" -f $dllPath, $dllVersion, $dllItem.Length, $dllHash)
Write-Host "Output directory: $resolvedOutDir"
