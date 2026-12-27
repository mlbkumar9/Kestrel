<#
Builds the setup program: crates/kestrel-setup with the MSI and a few facts about it appended.
crates/kestrel-setup/src/package.rs describes the layout and reads it.

  ./scripts/build-setup.ps1 -SetupBinary target/release/kestrel-setup.exe -Msi dist/Kestrel.msi `
      -StageDirectory stage -Output dist/Kestrel-setup.exe
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$SetupBinary,
    [Parameter(Mandatory = $true)][string]$Msi,
    # The files that went into the MSI. Their size is shown on the folder page.
    [Parameter(Mandatory = $true)][string]$StageDirectory,
    [Parameter(Mandatory = $true)][string]$Output
)

$ErrorActionPreference = 'Stop'

$SetupBinary = (Resolve-Path -LiteralPath $SetupBinary).Path
$Msi = (Resolve-Path -LiteralPath $Msi).Path
$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)

$installer = New-Object -ComObject WindowsInstaller.Installer
$database = $installer.OpenDatabase($Msi, 0)
function Get-MsiProperty([string]$Name) {
    $view = $database.OpenView("SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = '$Name'")
    [void]$view.Execute()
    $record = $view.Fetch()
    $value = $record.StringData(1)
    [void]$view.Close()
    foreach ($object in $record, $view) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($object) }
    $value
}
$info = [ordered]@{
    version        = Get-MsiProperty 'ProductVersion'
    product_code   = Get-MsiProperty 'ProductCode'
    installed_size = [long](Get-ChildItem -LiteralPath $StageDirectory -File -Recurse | Measure-Object -Property Length -Sum).Sum
}
foreach ($object in $database, $installer) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($object) }

if ($info.version -isnot [string] -or $info.product_code -isnot [string]) { throw "Could not read the properties of $Msi." }
$json = [System.Text.Encoding]::UTF8.GetBytes(($info | ConvertTo-Json -Compress))
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Output) | Out-Null
Copy-Item -LiteralPath $SetupBinary -Destination $Output -Force
$stream = [System.IO.File]::Open($Output, 'Append')
try {
    $source = [System.IO.File]::OpenRead($Msi)
    try { $source.CopyTo($stream) } finally { $source.Dispose() }
    foreach ($bytes in $json, [BitConverter]::GetBytes([uint32]$json.Length),
        [BitConverter]::GetBytes([uint64](Get-Item -LiteralPath $Msi).Length),
        [System.Text.Encoding]::ASCII.GetBytes('KESTREL-SETUP-01')) {
        $stream.Write($bytes, 0, $bytes.Length)
    }
}
finally { $stream.Dispose() }
Write-Output "Built $Output (Kestrel $($info.version), $($info.product_code))"
