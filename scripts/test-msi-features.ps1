<#
Checks silent installs with two small MSIs made from placeholder files: which shortcuts a silent install adds, and
that a silent upgrade keeps the folder and the shortcuts. Same warning as test-msi-wizard.ps1: disposable machines only.
#>
[CmdletBinding()]
param([string]$OutputDirectory = 'msi-features')

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$OutputDirectory = (Resolve-Path -LiteralPath $OutputDirectory).Path

function Assert-That {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "FAILED: $Message" }
    Write-Host "ok: $Message"
}

function Invoke-Msiexec([string]$Log, [string[]]$Arguments) {
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$(Join-Path $OutputDirectory $Log)`"")
    (Start-Process -FilePath 'msiexec.exe' -ArgumentList $all -Wait -PassThru).ExitCode
}

$stage = Join-Path $OutputDirectory 'stage'
foreach ($file in 'Kestrel.exe', 'tools\ffmpeg\LICENSE', 'tools\ffmpeg\bin\ffmpeg.exe', 'tools\ffmpeg\bin\ffprobe.exe',
    'tools\mkvtoolnix\COPYING.txt', 'tools\mkvtoolnix\mkvmerge.exe') {
    New-Item -ItemType File -Force -Path (Join-Path $stage $file) -Value "placeholder $file" | Out-Null
}
foreach ($file in 'LICENSE', 'README.md', 'THIRD_PARTY_NOTICES.md') { Copy-Item (Join-Path $repoRoot $file) $stage }
$first = Join-Path $OutputDirectory 'first.msi'
$second = Join-Path $OutputDirectory 'second.msi'
& (Join-Path $PSScriptRoot 'build-msi.ps1') -StageDirectory $stage -Version '9.0.1' -OutputMsi $first
& (Join-Path $PSScriptRoot 'build-msi.ps1') -StageDirectory $stage -Version '9.0.2' -OutputMsi $second

# An unexpected file must stop the build, or it would be missing from the installer.
$extra = Join-Path $stage 'tools\mkvtoolnix\extra.dll'
Set-Content -LiteralPath $extra -Value 'placeholder'
$message = ''
try { & (Join-Path $PSScriptRoot 'build-msi.ps1') -StageDirectory $stage -Version '9.0.3' -OutputMsi (Join-Path $OutputDirectory 'bad.msi') }
catch { $message = "$_" }
Assert-That ($message.Contains('not in kestrel.wxs: tools\mkvtoolnix\extra.dll')) 'the build stops when the package has an unknown file'

$startMenu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Kestrel\Kestrel.lnk'
$desktop = Join-Path $env:PUBLIC 'Desktop\Kestrel.lnk'
$programFolder = Join-Path $env:ProgramFiles 'Kestrel'
$folder = Join-Path $env:SystemDrive 'Apps\Silent Kestrel'

Assert-That ((Invoke-Msiexec 'default.log' '/i', "`"$first`"") -eq 0) 'silent install'
Assert-That (Test-Path -LiteralPath (Join-Path $programFolder 'Kestrel.exe')) "it uses $programFolder"
Assert-That (Test-Path -LiteralPath $startMenu) 'it adds the Start menu shortcut'
Assert-That (-not (Test-Path -LiteralPath $desktop)) 'it adds no desktop shortcut'
Assert-That ((Invoke-Msiexec 'default-remove.log' '/x', "`"$first`"") -eq 0) 'silent uninstall'
Assert-That (-not (Test-Path -LiteralPath $programFolder)) "nothing is left in $programFolder"

Assert-That ((Invoke-Msiexec 'custom.log' '/i', "`"$first`"", "INSTALLFOLDER=`"$folder`"", 'ADDLOCAL=ProductFeature,DesktopFeature') -eq 0) `
    'silent install into another folder with only the desktop shortcut'
Assert-That ((Test-Path -LiteralPath $desktop) -and -not (Test-Path -LiteralPath $startMenu)) 'only the desktop shortcut is there'

# An upgrade that stops after the old version was removed must bring it back. This copy of the MSI fails on purpose.
$failing = Join-Path $OutputDirectory 'failing.msi'
Copy-Item -LiteralPath $second -Destination $failing
$installer = New-Object -ComObject WindowsInstaller.Installer
$database = $installer.OpenDatabase($failing, 1)
foreach ($query in "INSERT INTO ``CustomAction`` (``Action``, ``Type``, ``Target``) VALUES ('StopOnPurpose', 19, 'Stopped on purpose')",
    "INSERT INTO ``InstallExecuteSequence`` (``Action``, ``Sequence``) VALUES ('StopOnPurpose', 6599)") {
    $view = $database.OpenView($query)
    $view.Execute()
    $view.Close()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
}
$database.Commit()
foreach ($object in $database, $installer) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($object) }
$exitCode = Invoke-Msiexec 'failed-upgrade.log' '/i', "`"$failing`""
Assert-That ($exitCode -eq 1603) "an upgrade stops half way (exit code $exitCode)"
$log = Get-Content -LiteralPath (Join-Path $OutputDirectory 'failed-upgrade.log') -Raw
Assert-That ($log -match 'Action ended [^\r\n]*RemoveExistingProducts\. Return value 1' -and $log.Contains('Stopped on purpose')) `
    'it stopped after the old version was removed'
Assert-That ((Test-Path -LiteralPath (Join-Path $folder 'Kestrel.exe')) -and (Test-Path -LiteralPath $desktop)) 'the old version is back'

Assert-That ((Invoke-Msiexec 'upgrade.log' '/i', "`"$second`"") -eq 0) 'silent upgrade'
Assert-That (Test-Path -LiteralPath (Join-Path $folder 'Kestrel.exe')) 'the upgrade keeps the folder'
Assert-That (-not (Test-Path -LiteralPath $programFolder)) "the upgrade puts nothing in $programFolder"
Assert-That ((Test-Path -LiteralPath $desktop) -and -not (Test-Path -LiteralPath $startMenu)) 'the upgrade keeps the choice of shortcuts'
Assert-That ((Invoke-Msiexec 'downgrade.log' '/i', "`"$first`"") -ne 0) 'an older installer is refused'
Assert-That ((Invoke-Msiexec 'upgrade-remove.log' '/x', "`"$second`"") -eq 0) 'silent uninstall'
Assert-That (-not (Test-Path -LiteralPath $folder) -and -not (Test-Path -LiteralPath $desktop)) 'nothing is left'

Write-Host "`nSilent install test passed."
