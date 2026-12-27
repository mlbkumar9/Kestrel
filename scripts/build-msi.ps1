<#
Builds the MSI with WiX Toolset 3.14, which GitHub's Windows runners include.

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

$work = Join-Path ([System.IO.Path]::GetTempPath()) "kestrel-msi-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Force -Path $work, (Split-Path -Parent $output) | Out-Null
try {
    & $candle -nologo -arch x64 "-dVersion=$Version" "-dStageDir=$stage" -out "$work\" (Join-Path $packaging 'kestrel.wxs')
    if ($LASTEXITCODE -ne 0) { throw "candle failed with exit code $LASTEXITCODE" }

    # ICE38, 43 and 57 expect per-user shortcuts, but this package installs for all users. ICE40 and 61 warn about
    # REINSTALLMODE and AllowSameVersionUpgrades, which kestrel.wxs sets on purpose.
    $suppressed = 'ICE38', 'ICE43', 'ICE57', 'ICE40', 'ICE61' | ForEach-Object { "-sice:$_" }
    & $light -nologo @suppressed -spdb -out $output (Join-Path $work 'kestrel.wixobj')
    if ($LASTEXITCODE -ne 0) { throw "light failed with exit code $LASTEXITCODE" }
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
Write-Output "Built $output (Kestrel $Version)"
