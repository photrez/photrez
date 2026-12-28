[CmdletBinding()]
param(
    [string]$BinaryPath = "target\dist\photrez.exe",
    [string]$OutDir = "dist-out"
)

$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$ManifestPath = Join-Path $RootDir "crates\photrez\Cargo.toml"
$ManifestText = Get-Content -LiteralPath $ManifestPath -Raw
if ($ManifestText -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw "Failed to parse version from $ManifestPath"
}
$Version = $Matches[1]

$CandidateBinary = if ([System.IO.Path]::IsPathRooted($BinaryPath)) { $BinaryPath } else { Join-Path $RootDir $BinaryPath }
$ResolvedBinary = (Resolve-Path -LiteralPath $CandidateBinary).Path
if (-not (Test-Path -LiteralPath $ResolvedBinary -PathType Leaf)) {
    throw "Missing Photrez binary: $ResolvedBinary"
}

foreach ($Notice in @("LICENSE", "NOTICE", "THIRD_PARTY.md")) {
    $NoticePath = Join-Path $RootDir $Notice
    if (-not (Test-Path -LiteralPath $NoticePath -PathType Leaf) -or (Get-Item -LiteralPath $NoticePath).Length -eq 0) {
        throw "Missing or empty notice file: $NoticePath"
    }
}

$ResolvedOutDir = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RootDir $OutDir }
New-Item -ItemType Directory -Path $ResolvedOutDir -Force | Out-Null

$InstallerPath = Join-Path $ResolvedOutDir "Photrez-$Version-x64-setup.exe"
$ZipPath = Join-Path $ResolvedOutDir "Photrez-$Version-windows-x64-portable.zip"

$Makensis = (Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source)
if (-not $Makensis) {
    $Candidate = "C:\Program Files (x86)\NSIS\makensis.exe"
    if (Test-Path -LiteralPath $Candidate -PathType Leaf) {
        $Makensis = $Candidate
    }
}
if (-not $Makensis) {
    throw "makensis.exe not found in PATH or C:\Program Files (x86)\NSIS"
}

$NsiScript = Join-Path $PSScriptRoot "photrez.nsi"
& $Makensis `
    "/V3" `
    "/DVERSION=$Version" `
    "/DBINARY_PATH=$ResolvedBinary" `
    "/DROOT_DIR=$RootDir" `
    "/DOUTPUT_FILE=$InstallerPath" `
    $NsiScript
if ($LASTEXITCODE -ne 0) {
    throw "makensis exited with code $LASTEXITCODE"
}

$StageDir = Join-Path ([System.IO.Path]::GetTempPath()) ("photrez-win-portable-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $StageDir -Force | Out-Null
try {
    Copy-Item -LiteralPath $ResolvedBinary -Destination (Join-Path $StageDir "photrez.exe")
    foreach ($Notice in @("LICENSE", "NOTICE", "THIRD_PARTY.md")) {
        Copy-Item -LiteralPath (Join-Path $RootDir $Notice) -Destination (Join-Path $StageDir $Notice)
    }
    if (Test-Path -LiteralPath $ZipPath) {
        Remove-Item -LiteralPath $ZipPath -Force
    }
    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal
} finally {
    Remove-Item -LiteralPath $StageDir -Recurse -Force -ErrorAction SilentlyContinue
}

# Smoke-check outputs: non-empty > 1 MB, valid PE header on setup.exe, required zip entries.
$MinBytes = 1048576
foreach ($Artifact in @($InstallerPath, $ZipPath)) {
    $Size = (Get-Item -LiteralPath $Artifact).Length
    if ($Size -lt $MinBytes) {
        throw "Artifact too small ($Size bytes): $Artifact"
    }
    Write-Host "Built $Artifact ($Size bytes)"
}

$Header = [System.IO.File]::ReadAllBytes($InstallerPath)[0..1]
if ($Header[0] -ne 0x4D -or $Header[1] -ne 0x5A) {
    throw "Installer does not have a valid PE MZ header: $InstallerPath"
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$Archive = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
try {
    $Entries = @($Archive.Entries | ForEach-Object { $_.FullName })
    foreach ($Required in @("photrez.exe", "LICENSE", "NOTICE", "THIRD_PARTY.md")) {
        if ($Entries -notcontains $Required) {
            throw "Portable zip missing required entry: $Required"
        }
    }
} finally {
    $Archive.Dispose()
}
