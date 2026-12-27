<#
Builds the Windows installer with WiX Toolset 3.14, which GitHub's Windows runners include.

  ./scripts/build-msi.ps1 -StageDirectory stage -Version 4.3.0 -OutputMsi dist/Kestrel.msi

StageDirectory is the unpacked portable zip made by package-windows.ps1.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$StageDirectory,
    [Parameter(Mandatory = $true)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory = $true)][string]$OutputMsi
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$packaging = Join-Path $repoRoot 'packaging\windows'
$stage = (Resolve-Path -LiteralPath $StageDirectory).Path.TrimEnd('\')
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputMsi)

if (-not $env:WIX) { throw 'WiX Toolset 3.14 is required (the WIX environment variable is not set).' }
$candle = Join-Path $env:WIX 'bin\candle.exe'
$light = Join-Path $env:WIX 'bin\light.exe'

$icon = Join-Path $stage 'kestrel.ico'
if (-not (Test-Path -LiteralPath $icon)) {
    Copy-Item -LiteralPath (Join-Path $repoRoot 'crates\kestrel-app\assets\kestrel.ico') -Destination $icon
}

# kestrel.wxs names every file. Stop if the package has gained or lost one, so none is left out of the installer.
$expected = @(
    'Kestrel.exe', 'LICENSE', 'README.md', 'THIRD_PARTY_NOTICES.md', 'kestrel.ico',
    'tools\ffmpeg\LICENSE', 'tools\ffmpeg\bin\ffmpeg.exe', 'tools\ffmpeg\bin\ffprobe.exe',
    'tools\mkvtoolnix\COPYING.txt', 'tools\mkvtoolnix\mkvmerge.exe'
)
$actual = Get-ChildItem -LiteralPath $stage -File -Recurse | ForEach-Object { $_.FullName.Substring($stage.Length + 1) }
$difference = Compare-Object -ReferenceObject $expected -DifferenceObject @($actual)
if ($difference) {
    $lines = $difference | ForEach-Object {
        if ($_.SideIndicator -eq '=>') { "not in kestrel.wxs: $($_.InputObject)" } else { "missing: $($_.InputObject)" }
    }
    throw "The staged files do not match packaging/windows/kestrel.wxs.`n$($lines -join "`n")"
}

$notices = [System.IO.File]::ReadAllText((Join-Path $stage 'THIRD_PARTY_NOTICES.md'))
function Get-ToolVersion([string]$Tool) {
    $match = [regex]::Match($notices, "(?ms)^## $Tool\s.*?^- Version: ``([^``]+)``")
    if (-not $match.Success) { throw "THIRD_PARTY_NOTICES.md has no version for $Tool." }
    $match.Groups[1].Value
}
$ffmpegVersion = Get-ToolVersion 'FFmpeg'
$mkvtoolnixVersion = Get-ToolVersion 'MKVToolNix'

function ConvertTo-Rtf([string]$Text) {
    $builder = New-Object System.Text.StringBuilder
    foreach ($character in $Text.ToCharArray()) {
        $code = [int]$character
        if ('\{}'.Contains($character)) { [void]$builder.Append('\').Append($character) }
        elseif ($code -gt 126) { [void]$builder.Append("\u$(if ($code -gt 32767) { $code - 65536 } else { $code })?") }
        else { [void]$builder.Append($character) }
    }
    $builder.ToString()
}

# The licence page shows LICENSE followed by THIRD_PARTY_NOTICES.md. Lines of one paragraph are joined so they wrap.
$rtf = New-Object System.Text.StringBuilder
[void]$rtf.Append('{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss Segoe UI;}}\fs17 ')
$license = [System.IO.File]::ReadAllText((Join-Path $stage 'LICENSE'))
foreach ($block in ("# Kestrel`n`n$license`n`n$notices" -replace "`r", '') -split "\n\s*\n") {
    foreach ($paragraph in $block.Trim() -split "\n(?=- )") {
        $line = ($paragraph -replace '\s*\n\s*', ' ') -replace '[`<>]', ''
        if ($line -match '^#+\s+(.*)$') { [void]$rtf.Append("\pard\sb120\sa80\b $(ConvertTo-Rtf $Matches[1])\b0\par`r`n") }
        elseif ($line) { [void]$rtf.Append("\pard\sa80 $(ConvertTo-Rtf $line)\par`r`n") }
    }
}
[void]$rtf.Append('}')

$work = Join-Path ([System.IO.Path]::GetTempPath()) "kestrel-msi-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Force -Path $work, (Split-Path -Parent $output) | Out-Null
try {
    $licenseRtf = Join-Path $work 'license.rtf'
    [System.IO.File]::WriteAllText($licenseRtf, $rtf.ToString(), [System.Text.Encoding]::ASCII)

    $extensions = @('-ext', 'WixUIExtension', '-ext', 'WixUtilExtension')
    & $candle -nologo -arch x64 @extensions "-dVersion=$Version" "-dStageDir=$stage" "-dPackagingDir=$packaging" `
        "-dLicenseRtf=$licenseRtf" "-dFfmpegVersion=$ffmpegVersion" "-dMkvToolnixVersion=$mkvtoolnixVersion" `
        -out "$work\" (Join-Path $packaging 'kestrel.wxs') (Join-Path $packaging 'ui.wxs')
    if ($LASTEXITCODE -ne 0) { throw "candle failed with exit code $LASTEXITCODE" }

    # ICE38, 43 and 57 expect per-user shortcuts, but this package installs for all users. ICE40 and 61 warn about
    # REINSTALLMODE and AllowSameVersionUpgrades, which kestrel.wxs sets on purpose.
    $suppressed = 'ICE38', 'ICE43', 'ICE57', 'ICE40', 'ICE61' | ForEach-Object { "-sice:$_" }
    & $light -nologo @extensions @suppressed -cultures:en-us -loc (Join-Path $packaging 'kestrel.wxl') -spdb `
        -out $output (Join-Path $work 'kestrel.wixobj') (Join-Path $work 'ui.wixobj')
    if ($LASTEXITCODE -ne 0) { throw "light failed with exit code $LASTEXITCODE" }
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
Write-Output "Built $output (Kestrel $Version, FFmpeg $ffmpegVersion, MKVToolNix $mkvtoolnixVersion)"
