<#
Uses the setup program the way a person would, with real mouse clicks and keys, saves a picture of every page and
checks the result:
  1. a cut download is refused, and Cancel leaves nothing behind;
  2. new install inside another folder, with both shortcuts, then "Open Kestrel now";
  3. the same setup again: repair, then remove;
  4. update of an older version in another folder: Kestrel must be closed first, stopping half way puts the old
     version back, and the update keeps the folder;
  5. the same without a window: /quiet and /uninstall.

It really installs and removes Kestrel: run it on a disposable machine (the CI windows-latest runner), never on a
machine that has Kestrel installed. It needs an elevated shell and a visible desktop.

  ./scripts/test-setup.ps1 -OldMsi old.msi -Setup setup.exe -ExpectedVersion 4.3.0
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OldMsi,
    [Parameter(Mandatory = $true)][string]$Setup,
    [Parameter(Mandatory = $true)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$ExpectedVersion,
    # Pictures of the pages and Windows Installer logs.
    [string]$OutputDirectory = 'setup-test',
    # For a setup made of placeholder files, which is too fast to stop and has no Kestrel to open.
    [switch]$Placeholder
)

$ErrorActionPreference = 'Stop'

$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this script from an elevated shell.'
}
$OldMsi = (Resolve-Path -LiteralPath $OldMsi).Path
$Setup = (Resolve-Path -LiteralPath $Setup).Path
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$OutputDirectory = (Resolve-Path -LiteralPath $OutputDirectory).Path

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class Win {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, IntPtr extra);
    public static string Title(IntPtr window) { var text = new StringBuilder(256); GetWindowText(window, text, 256); return text.ToString(); }
    public static void Click(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(80);
        mouse_event(0x0002, 0, 0, 0, IntPtr.Zero);
        System.Threading.Thread.Sleep(40);
        mouse_event(0x0004, 0, 0, 0, IntPtr.Zero);
    }
}
'@

function Assert-That {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "FAILED: $Message" }
    Write-Host "ok: $Message"
}

# Where the controls are in the window, which has a fixed size (WIDTH and HEIGHT in crates/kestrel-setup/src/view.rs).
$primary = 820, 566
$cancel = 300, 566
$accept = 288, 500
$folderBox = 484, 194
$startMenuBox = 307, 327
$desktopBox = 307, 357
$openBox = 289, 337
$repairCard = 484, 170
$removeCard = 484, 253
$dialogGo = 598, 337

$script:process = $null

function Start-Setup([string]$Log, [string]$File = $Setup) {
    $env:KESTREL_SETUP_LOG = Join-Path $OutputDirectory $Log
    $script:process = Start-Process -FilePath $File -PassThru
}

# Waits until the title of the window names $Page, then saves a picture.
function Wait-Page([string]$Page, [string]$Picture, [int]$Seconds = 60) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    $title = ''
    while ((Get-Date) -lt $deadline) {
        if ($script:process.HasExited) { throw "Setup ended with $($script:process.ExitCode) before the page '$Page'" }
        $script:process.Refresh()
        $title = [Win]::Title($script:process.MainWindowHandle)
        if ($title -eq "Kestrel Setup: $Page") {
            Write-Host "page: $Page"
            if ($Picture) { Save-Picture $Picture }
            return
        }
        Start-Sleep -Milliseconds 40
    }
    Save-Picture 'unexpected'
    throw "The page '$Page' did not appear. The title is '$title'."
}

function Get-Picture {
    $window = $script:process.MainWindowHandle
    $size = New-Object Win+Rect
    $corner = New-Object Win+Point
    [void][Win]::GetClientRect($window, [ref]$size)
    [void][Win]::ClientToScreen($window, [ref]$corner)
    $bitmap = New-Object System.Drawing.Bitmap $size.Right, $size.Bottom
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($corner.X, $corner.Y, 0, 0, $bitmap.Size)
    $graphics.Dispose()
    $bitmap
}

function Save-Picture([string]$Name) {
    [void][Win]::SetForegroundWindow($script:process.MainWindowHandle)
    Start-Sleep -Milliseconds 400
    $bitmap = Get-Picture
    $bitmap.Save((Join-Path $OutputDirectory "$Name.png"))
    $bitmap.Dispose()
}

function Push([int[]]$At) {
    $corner = New-Object Win+Point
    [void][Win]::SetForegroundWindow($script:process.MainWindowHandle)
    [void][Win]::ClientToScreen($script:process.MainWindowHandle, [ref]$corner)
    [Win]::Click($corner.X + $At[0], $corner.Y + $At[1])
    Start-Sleep -Milliseconds 250
}

# A ticked box is filled with the accent colour of the app.
function Test-Ticked([int[]]$Box) {
    $bitmap = Get-Picture
    $pixel = $bitmap.GetPixel($Box[0] - 5, $Box[1])
    $bitmap.Dispose()
    $pixel.R -gt 200 -and $pixel.G -lt 170 -and $pixel.B -lt 120
}

function Wait-End([string]$Message = 'setup ended') {
    Assert-That ($script:process.WaitForExit(60000)) $Message
}

function Invoke-Silent([string[]]$Arguments, [string]$Log) {
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$(Join-Path $OutputDirectory $Log)`"")
    $process = Start-Process -FilePath 'msiexec.exe' -ArgumentList $all -Wait -PassThru
    Assert-That ($process.ExitCode -eq 0) "msiexec $($Arguments -join ' ') succeeded (exit code $($process.ExitCode))"
}

function Get-KestrelEntry {
    foreach ($root in 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall') {
        Get-ChildItem -LiteralPath $root | Where-Object { $_.GetValue('DisplayName') -eq 'Kestrel' } | ForEach-Object {
            [pscustomobject]@{
                ProductCode = $_.PSChildName
                Version = $_.GetValue('DisplayVersion')
                Location = "$($_.GetValue('InstallLocation'))".TrimEnd('\')
            }
        }
    }
}

$startMenu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Kestrel\Kestrel.lnk'
$desktop = Join-Path $env:PUBLIC 'Desktop\Kestrel.lnk'
$programFolder = Join-Path $env:ProgramFiles 'Kestrel'

function Assert-Installed([string]$Folder) {
    $entries = @(Get-KestrelEntry)
    Assert-That ($entries.Count -eq 1) 'exactly one Kestrel in Installed apps'
    Assert-That ($entries[0].Version -eq $ExpectedVersion) "Installed apps shows version $ExpectedVersion"
    Assert-That ($entries[0].Location -eq $Folder) "Installed apps has the install folder (found $($entries[0].Location))"
    foreach ($file in 'Kestrel.exe', 'LICENSE', 'README.md', 'THIRD_PARTY_NOTICES.md', 'kestrel.ico',
        'tools\ffmpeg\LICENSE', 'tools\ffmpeg\bin\ffmpeg.exe', 'tools\ffmpeg\bin\ffprobe.exe',
        'tools\mkvtoolnix\COPYING.txt', 'tools\mkvtoolnix\mkvmerge.exe') {
        Assert-That (Test-Path -LiteralPath (Join-Path $Folder $file)) "installed $file"
    }
}

function Assert-Removed([string]$Folder) {
    Assert-That (@(Get-KestrelEntry).Count -eq 0) 'Kestrel is gone from Installed apps'
    foreach ($path in $Folder, $startMenu, (Split-Path -Parent $startMenu), $desktop) {
        Assert-That (-not (Test-Path -LiteralPath $path)) "removed $path"
    }
    Assert-That (-not (Test-Path -LiteralPath 'HKLM:\Software\mlbkumar9\Kestrel')) 'removed the registry values'
}

Assert-That (@(Get-KestrelEntry).Count -eq 0) 'no Kestrel is installed before the test'

Write-Host "`n== 1. A cut download, and Cancel =="
$cut = Join-Path $OutputDirectory 'cut.exe'
Copy-Item -LiteralPath $Setup -Destination $cut
$stream = [System.IO.File]::OpenWrite($cut)
$stream.SetLength($stream.Length - 100)
$stream.Dispose()
Start-Setup 'cut.log' $cut
Wait-Page 'stopped' '14-cut-download'
Push $primary
Wait-End
Remove-Item -LiteralPath $cut
foreach ($steps in 0..2) {
    Start-Setup 'cancel.log'
    Wait-Page 'welcome'
    if ($steps -ge 1) { Push $primary; Wait-Page 'licence' }
    if ($steps -ge 2) { Push $accept; Push $primary; Wait-Page 'folder and shortcuts' }
    Push $cancel
    Wait-End "Cancel on page $($steps + 1) closes the setup"
}
Assert-That (@(Get-KestrelEntry).Count -eq 0) 'nothing was installed'

Write-Host "`n== 2. New install =="
$parent = Join-Path $env:SystemDrive 'My Apps'
$folder = Join-Path $parent 'Kestrel'
$otherReadme = Join-Path $parent 'README.md'
New-Item -ItemType File -Force -Path $otherReadme -Value 'not from Kestrel' | Out-Null
Start-Setup 'new-install.log'
Wait-Page 'welcome' '1-welcome'
Push $primary
Wait-Page 'licence' '2-licence'
Push $primary
Start-Sleep -Milliseconds 500
Wait-Page 'licence'
Write-Host 'ok: Next waits until the licence is accepted'
Push $accept
Assert-That (Test-Ticked $accept) 'the licence can be accepted'
Push $primary
Wait-Page 'folder and shortcuts' '3-folder-and-shortcuts'
Assert-That ((Test-Ticked $startMenuBox) -and -not (Test-Ticked $desktopBox)) 'the Start menu shortcut is ticked, the desktop shortcut is not'
Push $folderBox
[System.Windows.Forms.SendKeys]::SendWait("^a$parent")
Push $desktopBox
Assert-That (Test-Ticked $desktopBox) 'the desktop shortcut can be ticked'
Save-Picture '4-other-folder'
Push $primary
if (-not $Placeholder) { Wait-Page 'working' '5-installing' }
Wait-Page 'finished' '6-finished' 600
Push $primary
Wait-End
Assert-Installed $folder
Assert-That ((Get-Content -LiteralPath $otherReadme -Raw) -eq 'not from Kestrel') 'a README.md in the chosen folder is not touched'
$shell = New-Object -ComObject WScript.Shell
foreach ($shortcut in $startMenu, $desktop) {
    Assert-That (Test-Path -LiteralPath $shortcut) "created $shortcut"
    Assert-That ($shell.CreateShortcut($shortcut).TargetPath -eq (Join-Path $folder 'Kestrel.exe')) 'it opens the installed Kestrel'
}
function Get-RunningKestrel { Get-Process -Name 'Kestrel' -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$folder\*" } }
if (-not $Placeholder) {
    Start-Sleep -Seconds 3
    Assert-That ([bool](Get-RunningKestrel)) '"Open Kestrel now" started Kestrel'
    Get-RunningKestrel | Stop-Process -Force
    Start-Sleep -Seconds 1
}

Write-Host "`n== 3. Repair and remove =="
Remove-Item -LiteralPath (Join-Path $folder 'kestrel.ico'), $desktop
Start-Setup 'repair.log'
Wait-Page 'repair or remove' '7-repair-or-remove'
Push $repairCard
Wait-Page 'finished' '8-repaired' 600
Push $primary
Wait-End
Assert-Installed $folder
Assert-That (Test-Path -LiteralPath $desktop) 'the repair put the shortcut back'
Start-Setup 'remove.log'
Wait-Page 'repair or remove'
Push $removeCard
Wait-Page 'finished' '9-removed' 300
Push $primary
Wait-End
Assert-Removed $folder

Write-Host "`n== 4. Update =="
$folder = Join-Path $env:SystemDrive 'Apps\Older Kestrel'
Invoke-Silent @('/i', "`"$OldMsi`"", "INSTALLFOLDER=`"$folder`"") 'old-install.log'
$old = @(Get-KestrelEntry)
Assert-That ($old.Count -eq 1 -and (Test-Path -LiteralPath (Join-Path $folder 'Kestrel.exe'))) "Kestrel $($old[0].Version) is installed"
Start-Process -FilePath (Join-Path $folder 'Kestrel.exe')
Start-Sleep -Seconds 3
Start-Setup 'update.log'
Wait-Page 'welcome' '10-update'
Push $primary
Wait-Page 'licence'
Push $accept
Push $primary
Wait-Page 'folder and shortcuts' '11-update-folder'
Assert-That ((Test-Ticked $startMenuBox) -and -not (Test-Ticked $desktopBox)) 'the shortcuts are as they were'
Push $primary
if (Get-RunningKestrel) {
    Wait-Page 'close Kestrel' '12-close-kestrel'
    Get-RunningKestrel | Stop-Process -Force
    Start-Sleep -Seconds 1
    Push $dialogGo
}
else { throw 'FAILED: the old Kestrel did not start, so the question to close it was not tested' }
if (-not $Placeholder) {
    Wait-Page 'working'
    Push $cancel
    Wait-Page 'stop?' '13-stop'
    Push $dialogGo
    Wait-Page 'folder and shortcuts' '15-stopped' 300
    $entries = @(Get-KestrelEntry)
    Assert-That ($entries.Count -eq 1 -and $entries[0].Version -eq $old[0].Version) 'after stopping, the old version is still installed'
    Assert-That ((Test-Path -LiteralPath (Join-Path $folder 'Kestrel.exe')) -and (Test-Path -LiteralPath $startMenu)) 'its files and shortcut are there'
    Push $primary
}
Wait-Page 'finished' '16-updated' 600
Push $openBox
Assert-That (-not (Test-Ticked $openBox)) '"Open Kestrel now" can be cleared'
Push $primary
Wait-End
Assert-Installed $folder
Assert-That (Test-Path -LiteralPath $startMenu) 'the Start menu shortcut is there'
Assert-That (-not (Test-Path -LiteralPath $desktop)) 'no desktop shortcut was added'
Assert-That (-not (Test-Path -LiteralPath $programFolder)) "nothing was installed in $programFolder"
Assert-That (-not (Get-RunningKestrel)) 'Kestrel does not open when the box is cleared'

Write-Host "`n== 5. Without a window =="
function Invoke-Setup([string[]]$Arguments) { (Start-Process -FilePath $Setup -ArgumentList $Arguments -Wait -PassThru).ExitCode }
$env:KESTREL_SETUP_LOG = Join-Path $OutputDirectory 'quiet.log'
Assert-That ((Invoke-Setup '/uninstall') -eq 0) '/uninstall'
Assert-Removed $folder
# An administrator can forbid installations. Setup passes on the exit code of Windows Installer.
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Installer'
if (-not (Test-Path -LiteralPath $policy)) { New-Item -Path $policy -Force | Out-Null }
Set-ItemProperty -LiteralPath $policy -Name 'DisableMSI' -Value 2 -Type DWord
$code = Invoke-Setup '/quiet'
Remove-ItemProperty -LiteralPath $policy -Name 'DisableMSI'
Assert-That ($code -eq 1625) "/quiet returns 1625 when a policy forbids it (found $code)"
Assert-That (@(Get-KestrelEntry).Count -eq 0) 'nothing was installed'
Assert-That ((Invoke-Setup '/quiet', '/desktop') -eq 0) '/quiet /desktop'
Assert-Installed $programFolder
Assert-That ((Test-Path -LiteralPath $startMenu) -and (Test-Path -LiteralPath $desktop)) 'both shortcuts are there'
$key = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$(@(Get-KestrelEntry)[0].ProductCode)"
Assert-That ((Get-ItemProperty -LiteralPath $key).NoRepair -eq 1) 'Control Panel does not offer a repair that needs the MSI'
Assert-That ((Invoke-Setup '/quiet') -eq 0) '/quiet again changes nothing'
Assert-That ((Invoke-Setup '/nonsense') -eq 87) 'an unknown option is refused'
Assert-That ((Invoke-Setup '/uninstall') -eq 0) '/uninstall'
Assert-Removed $programFolder

Write-Host "`nSetup test passed."
