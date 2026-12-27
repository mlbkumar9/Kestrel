param(
    [Parameter(Mandatory = $true)]
    [string]$BinaryPath,
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [Parameter(Mandatory = $true)]
    [string]$OutputDirectory,
    # File name of the executable inside the package (Kestrel.exe for the GPUI app).
    [string]$ExeName = "Kestrel.exe",
    # Archive file name; defaults to Kestrel-<Tag>-windows-x64.zip.
    [string]$ArchiveName = ""
)

$ErrorActionPreference = "Stop"

if ($Tag -notmatch '^[A-Za-z0-9._-]+$') {
    throw "Tag must contain only letters, numbers, dots, underscores, or hyphens."
}
if ($ExeName -notmatch '^[A-Za-z0-9._-]+\.exe$') {
    throw "ExeName must be a plain file name ending in .exe."
}
if ([string]::IsNullOrWhiteSpace($ArchiveName)) {
    $ArchiveName = "Kestrel-$Tag-windows-x64.zip"
}
if ($ArchiveName -notmatch '^[A-Za-z0-9._-]+\.zip$') {
    throw "ArchiveName must be a plain file name ending in .zip."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$binary = (Resolve-Path -LiteralPath $BinaryPath).Path
$output = [System.IO.Path]::GetFullPath($OutputDirectory)

# .cargo/config.toml links the C runtime statically. A build that lost that setting would not start on a clean Windows.
$binaryText = [System.Text.Encoding]::GetEncoding(28591).GetString([System.IO.File]::ReadAllBytes($binary))
if ($binaryText -match '(?i)(vcruntime|msvcp)\d+(_\d)?\.dll') {
    throw "$BinaryPath needs $($Matches[0]) from the Visual C++ Redistributable. Check .cargo/config.toml."
}
$ffmpegVersion = "9.1-full_build-www.gyan.dev"
$ffmpegUrl = "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build.7z"
$ffmpegSha256 = "1a86f2c8b51b4990ae9a0b0f8bd4f345f5c79389d293ac3fda128a58ec507b16"
$mkvtoolnixVersion = "103.0"
$mkvtoolnixUrl = "https://mkvtoolnix.download/windows/releases/103.0/mkvtoolnix-64-bit-103.0.7z"
$mkvtoolnixSha256 = "01d76dbfdbd5615d9e02f69b0710d1429a902d47a98c8eee33bd884c4fcb3cbf"
$work = Join-Path ([System.IO.Path]::GetTempPath()) "kestrel-package-$([guid]::NewGuid().ToString('N'))"
$stage = Join-Path $work "stage"
$ffmpegExtract = Join-Path $work "ffmpeg"
$mkvtoolnixExtract = Join-Path $work "mkvtoolnix"
$ffmpegArchive = Join-Path $work "ffmpeg.7z"

function Assert-Sha256([string]$Path, [string]$Expected, [string]$Label) {
    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $Expected) {
        throw "$Label download has SHA-256 $actual; expected $Expected."
    }
}
$mkvtoolnixArchive = Join-Path $work "mkvtoolnix.7z"

try {
    New-Item -ItemType Directory -Path $stage, $ffmpegExtract, $mkvtoolnixExtract, $output -Force | Out-Null

    $sevenZipCommand = Get-Command -Name @("7z.exe", "7z", "7zz") `
        -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    $sevenZip = $sevenZipCommand.Source
    if (-not $sevenZip) {
        $programFilesPaths = @($env:ProgramFiles, ${env:ProgramFiles(x86)}) |
            Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        $sevenZipCandidates = $programFilesPaths |
            ForEach-Object { Join-Path $_ "7-Zip/7z.exe" }
        $sevenZip = $sevenZipCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    }
    if (-not $sevenZip) {
        throw "7-Zip is required to extract the FFmpeg and MKVToolNix archives."
    }

    Invoke-WebRequest -Uri $ffmpegUrl -OutFile $ffmpegArchive
    Assert-Sha256 $ffmpegArchive $ffmpegSha256 "FFmpeg $ffmpegVersion"
    & $sevenZip x $ffmpegArchive "-o$ffmpegExtract" -y | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "7-Zip failed to extract FFmpeg $ffmpegVersion."
    }
    $ffmpegExe = Get-ChildItem -LiteralPath $ffmpegExtract -Filter "ffmpeg.exe" -File -Recurse | Select-Object -First 1
    $ffprobeExe = Get-ChildItem -LiteralPath $ffmpegExtract -Filter "ffprobe.exe" -File -Recurse | Select-Object -First 1
    if (-not $ffmpegExe -or -not $ffprobeExe) {
        throw "FFmpeg $ffmpegVersion archive is missing ffmpeg.exe or ffprobe.exe."
    }

    $ffmpegRoot = $ffmpegExe.Directory.Parent.FullName
    $ffmpegLicense = Get-ChildItem -LiteralPath $ffmpegRoot -File -Recurse |
        Where-Object { $_.Name -match '^LICENSE(?:\..*)?$' } |
        Select-Object -First 1
    if (-not $ffmpegLicense) {
        throw "FFmpeg $ffmpegVersion archive does not contain a license file."
    }

    Invoke-WebRequest -Uri $mkvtoolnixUrl -OutFile $mkvtoolnixArchive
    Assert-Sha256 $mkvtoolnixArchive $mkvtoolnixSha256 "MKVToolNix $mkvtoolnixVersion"
    & $sevenZip x $mkvtoolnixArchive "-o$mkvtoolnixExtract" -y | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "7-Zip failed to extract MKVToolNix $mkvtoolnixVersion."
    }
    $mkvmergeExe = Get-ChildItem -LiteralPath $mkvtoolnixExtract -Filter "mkvmerge.exe" -File -Recurse | Select-Object -First 1
    $mkvtoolnixLicense = Get-ChildItem -LiteralPath $mkvtoolnixExtract -Filter "COPYING*" -File -Recurse | Select-Object -First 1
    if (-not $mkvmergeExe -or -not $mkvtoolnixLicense) {
        throw "MKVToolNix $mkvtoolnixVersion archive is missing mkvmerge.exe or COPYING."
    }

    $ffmpegBin = Join-Path $stage "tools/ffmpeg/bin"
    $mkvtoolnixBin = Join-Path $stage "tools/mkvtoolnix"
    New-Item -ItemType Directory -Path $ffmpegBin, $mkvtoolnixBin -Force | Out-Null
    Copy-Item -LiteralPath $ffmpegExe.FullName -Destination $ffmpegBin
    Copy-Item -LiteralPath $ffprobeExe.FullName -Destination $ffmpegBin
    Copy-Item -LiteralPath $ffmpegLicense.FullName -Destination (Join-Path (Split-Path -Parent $ffmpegBin) "LICENSE")
    Copy-Item -LiteralPath $mkvmergeExe.FullName -Destination $mkvtoolnixBin
    Copy-Item -LiteralPath $mkvtoolnixLicense.FullName -Destination $mkvtoolnixBin
    Get-ChildItem -LiteralPath $mkvmergeExe.Directory.FullName -Filter "*.dll" -File |
        Copy-Item -Destination $mkvtoolnixBin

    Copy-Item -LiteralPath $binary -Destination (Join-Path $stage $ExeName)
    Copy-Item -LiteralPath (Join-Path $repoRoot "README.md") -Destination $stage
    Copy-Item -LiteralPath (Join-Path $repoRoot "LICENSE") -Destination $stage
    Copy-Item -LiteralPath (Join-Path $repoRoot "THIRD_PARTY_NOTICES.md") -Destination $stage

    $archive = Join-Path $output $ArchiveName
    if (Test-Path -LiteralPath $archive) {
        Remove-Item -LiteralPath $archive -Force
    }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $archive -CompressionLevel Optimal
    Write-Output "Packaged Kestrel $Tag with FFmpeg $ffmpegVersion and MKVToolNix ${mkvtoolnixVersion}: $archive"
}
finally {
    if (Test-Path -LiteralPath $work) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
