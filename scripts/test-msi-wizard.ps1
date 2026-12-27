<#
Clicks through the setup wizard of the Windows installer the way a person would, saves a picture of every page and
checks the result (first it cancels, and checks that nothing is installed):
  1. new install into another folder, with both shortcuts, then "Open Kestrel now";
  2. the same MSI again: remove Kestrel, and check that nothing is left;
  3. upgrade of an older MSI that was installed in another folder: the folder is kept and one Kestrel remains.

It really installs and removes Kestrel: run it on a disposable machine (the CI windows-latest runner), never on a
machine that has Kestrel installed. It needs an elevated shell and a visible desktop.

  ./scripts/test-msi-wizard.ps1 -OldMsi old.msi -NewMsi new.msi -ExpectedVersion 4.3.0
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OldMsi,
    [Parameter(Mandatory = $true)][string]$NewMsi,
    [Parameter(Mandatory = $true)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$ExpectedVersion,
    # Pictures of the pages and msiexec logs.
    [string]$OutputDirectory = 'msi-wizard'
)

$ErrorActionPreference = 'Stop'

$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this script from an elevated shell.'
}
$OldMsi = (Resolve-Path -LiteralPath $OldMsi).Path
$NewMsi = (Resolve-Path -LiteralPath $NewMsi).Path
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$OutputDirectory = (Resolve-Path -LiteralPath $OutputDirectory).Path

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Win {
    delegate bool EnumProc(IntPtr window, IntPtr parameter);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc callback, IntPtr parameter);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SendMessageW")] static extern IntPtr SendText(IntPtr window, uint message, IntPtr size, StringBuilder text);
    [DllImport("user32.dll", EntryPoint = "SendMessageW")] public static extern IntPtr Send(IntPtr window, uint message, IntPtr first, IntPtr second);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    public static string ClassOf(IntPtr window) { var text = new StringBuilder(256); GetClassName(window, text, 256); return text.ToString(); }
    public static string TextOf(IntPtr window) { var text = new StringBuilder(65536); SendText(window, 0x000D, (IntPtr)65536, text); return text.ToString(); }
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, IntPtr extra);
    public static void Click(IntPtr control) {
        Rect rect; GetWindowRect(control, out rect);
        SetCursorPos(rect.Left + Math.Min(12, (rect.Right - rect.Left) / 2), (rect.Top + rect.Bottom) / 2);
        mouse_event(0x0002, 0, 0, 0, IntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, IntPtr.Zero);
    }
    public static IntPtr[] Dialogs() {
        var found = new List<IntPtr>();
        EnumWindows((window, _) => { if (IsWindowVisible(window) && ClassOf(window).StartsWith("MsiDialog")) found.Add(window); return true; }, IntPtr.Zero);
        return found.ToArray();
    }
    public static IntPtr[] Children(IntPtr parent) {
        var found = new List<IntPtr>();
        EnumChildWindows(parent, (window, _) => { if (IsWindowVisible(window)) found.Add(window); return true; }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@

function Assert-That {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "FAILED: $Message" }
    Write-Host "ok: $Message"
}

function Save-Picture([IntPtr]$Window, [string]$Name) {
    [void][Win]::SetForegroundWindow($Window)
    Start-Sleep -Milliseconds 400
    $rect = New-Object Win+Rect
    [void][Win]::GetWindowRect($Window, [ref]$rect)
    $bitmap = New-Object System.Drawing.Bitmap ($rect.Right - $rect.Left), ($rect.Bottom - $rect.Top)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
    $bitmap.Save((Join-Path $OutputDirectory "$Name.png"))
    $graphics.Dispose()
    $bitmap.Dispose()
}

# Waits for the wizard page that shows $Text, saves its picture and returns its window and texts.
function Wait-Page {
    param([string]$Text, [string]$Picture, [int]$Seconds = 60)
    $deadline = (Get-Date).AddSeconds($Seconds)
    $seen = ''
    while ((Get-Date) -lt $deadline) {
        foreach ($window in [Win]::Dialogs()) {
            $texts = [Win]::Children($window) | ForEach-Object { [Win]::TextOf($_) }
            $seen = $texts -join ' | '
            if ($seen.Contains($Text)) {
                if ($Picture) { Save-Picture $window $Picture }
                Write-Host "page: $Text"
                return [pscustomobject]@{ Window = $window; Text = $seen }
            }
        }
        Start-Sleep -Milliseconds 200
    }
    throw "The wizard page with '$Text' did not appear. Last page: $seen"
}

function Find-Control($Page, [string]$Class, [string]$Label) {
    foreach ($child in [Win]::Children($Page.Window)) {
        if ([Win]::ClassOf($child) -like "*$Class*" -and
            (-not $Label -or [Win]::TextOf($child).Replace('&', '') -eq $Label)) { return $child }
    }
    throw "Control '$Label' ($Class) is not on the page: $($Page.Text)"
}

function Push-Button($Page, [string]$Label) {
    $button = Find-Control $Page 'Button' $Label
    $deadline = (Get-Date).AddSeconds(20)
    while (-not [Win]::IsWindowEnabled($button)) {
        if ((Get-Date) -gt $deadline) { throw "'$Label' stays disabled" }
        Start-Sleep -Milliseconds 100
    }
    [void][Win]::SetForegroundWindow($Page.Window)
    [Win]::Click($button)
    Start-Sleep -Milliseconds 300
}

# Cancel must ask first on every page, and No must go back to the same page.
function Test-Cancel($Page, [string]$Picture) {
    Push-Button $Page 'Cancel'
    $question = Wait-Page 'Are you sure you want to cancel' $Picture
    Push-Button $question 'No'
    $deadline = (Get-Date).AddSeconds(10)
    while (-not [Win]::IsWindowEnabled($Page.Window)) {
        if ((Get-Date) -gt $deadline) { throw 'the page stays inactive after No' }
        Start-Sleep -Milliseconds 100
    }
    Write-Host 'ok: Cancel asks first'
}

function Test-Ticked($Page, [string]$Label) {
    [Win]::Send((Find-Control $Page 'Button' $Label), 0x00F0, [IntPtr]::Zero, [IntPtr]::Zero) -eq [IntPtr]1 # BM_GETCHECK
}

function Get-Folder($Page) { [Win]::TextOf((Find-Control $Page 'Edit')).TrimEnd('\') }

function Start-Wizard([string]$Msi, [string]$Log) {
    Start-Process -FilePath 'msiexec.exe' -PassThru -ArgumentList '/i', "`"$Msi`"", '/l*v', "`"$(Join-Path $OutputDirectory $Log)`""
}

function Wait-Wizard($Process) {
    if (-not $Process.WaitForExit(60000)) { throw 'msiexec did not end after the last page' }
    Assert-That ($Process.ExitCode -eq 0) "setup ended with exit code $($Process.ExitCode)"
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

Write-Host "`n== 0. Cancel =="
$setup = Start-Wizard $NewMsi 'cancel.log'
Push-Button (Wait-Page 'Setup will install Kestrel') 'Next'
Push-Button (Wait-Page 'What you can do') 'Cancel'
Push-Button (Wait-Page 'Are you sure you want to cancel' '14-cancel') 'Yes'
Push-Button (Wait-Page 'was interrupted' '15-cancelled') 'Finish'
Assert-That ($setup.WaitForExit(60000) -and $setup.ExitCode -eq 1602) 'setup ended as cancelled'
Assert-That (@(Get-KestrelEntry).Count -eq 0) 'nothing was installed'

Write-Host "`n== 1. New install through the wizard =="
$parent = Join-Path $env:SystemDrive 'My Apps'
$folder = Join-Path $parent 'Kestrel'
$otherReadme = Join-Path $parent 'README.md'
New-Item -ItemType File -Force -Path $otherReadme -Value 'not from Kestrel' | Out-Null
$setup = Start-Wizard $NewMsi 'new-install.log'
$page = Wait-Page 'Setup will install Kestrel' '1-welcome'
Test-Cancel $page
Push-Button $page 'Next'
$page = Wait-Page 'What you can do' '2-about'
Test-Cancel $page
Push-Button $page 'Next'
$page = Wait-Page 'I &accept the licence terms' '3-licence'
Test-Cancel $page
Assert-That (-not [Win]::IsWindowEnabled((Find-Control $page 'Button' 'Next'))) 'Next waits until the licence is accepted'
Push-Button $page 'I accept the licence terms'
Push-Button $page 'Next'
$page = Wait-Page 'Kestrel gets a folder of its own' '4-folder'
Test-Cancel $page
Assert-That ((Get-Folder $page) -eq $programFolder) "a new install suggests $programFolder"
[Win]::Click((Find-Control $page 'Edit'))
[System.Windows.Forms.SendKeys]::SendWait("^a$parent")
Assert-That ((Get-Folder $page) -eq $parent) 'another folder can be typed'
Push-Button $page 'Next'
$page = Wait-Page 'Create a shortcut' '5-shortcuts'
Test-Cancel $page
Assert-That (Test-Ticked $page 'In the Start menu') 'the Start menu shortcut is ticked'
Assert-That (-not (Test-Ticked $page 'On the desktop')) 'the desktop shortcut is not ticked'
Push-Button $page 'On the desktop'
Push-Button $page 'Next'
$page = Wait-Page 'Click Install to start' '6-ready'
Test-Cancel $page
Assert-That ($page.Text.Contains($folder)) "the last page before the install names the Kestrel folder inside the chosen one ($($page.Text))"
Push-Button $page 'Install'
[void](Wait-Page 'Installing Kestrel' '7-progress')
$page = Wait-Page 'Setup is finished' '8-finished' 600
Push-Button $page 'Finish'
Wait-Wizard $setup
Assert-Installed $folder
Assert-That ((Get-Content -LiteralPath $otherReadme -Raw) -eq 'not from Kestrel') 'a README.md in the chosen folder is not touched'
$shell = New-Object -ComObject WScript.Shell
foreach ($shortcut in $startMenu, $desktop) {
    Assert-That (Test-Path -LiteralPath $shortcut) "created $shortcut"
    Assert-That ($shell.CreateShortcut($shortcut).TargetPath -eq (Join-Path $folder 'Kestrel.exe')) 'it opens the installed Kestrel'
}
$log = Get-Content -LiteralPath (Join-Path $OutputDirectory 'new-install.log') -Raw
Assert-That ($log -match 'Action ended [^\r\n]*LaunchKestrel\. Return value 1') '"Open Kestrel now" started Kestrel'
Get-Process -Name 'Kestrel' -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$folder\*" } | Stop-Process -Force
Start-Sleep -Seconds 2

Write-Host "`n== 2. Remove through the wizard =="
$setup = Start-Wizard $NewMsi 'remove.log'
Push-Button (Wait-Page 'is already installed' '9-installed') 'Next'
Push-Button (Wait-Page 'Choose what to do' '10-repair-or-remove') 'Remove'
Push-Button (Wait-Page 'Click Remove to remove Kestrel') 'Remove'
Push-Button (Wait-Page 'Setup has made the changes' '11-removed' 300) 'Finish'
Wait-Wizard $setup
Assert-Removed $folder

Write-Host "`n== 3. Upgrade through the wizard =="
$folder = Join-Path $env:SystemDrive 'Apps\Older Kestrel'
Invoke-Silent @('/i', "`"$OldMsi`"", "INSTALLFOLDER=`"$folder`"") 'old-install.log'
$old = @(Get-KestrelEntry)
Assert-That ($old.Count -eq 1 -and (Test-Path -LiteralPath (Join-Path $folder 'Kestrel.exe'))) "Kestrel $($old[0].Version) is installed"
$setup = Start-Wizard $NewMsi 'upgrade.log'
Push-Button (Wait-Page 'An earlier version of Kestrel is installed' '12-upgrade') 'Next'
Push-Button (Wait-Page 'What you can do') 'Next'
$page = Wait-Page 'I &accept the licence terms'
Push-Button $page 'I accept the licence terms'
Push-Button $page 'Next'
$page = Wait-Page 'Kestrel gets a folder of its own' '13-upgrade-folder'
Assert-That ((Get-Folder $page) -eq $folder) "the upgrade suggests the folder of the installed Kestrel (found $(Get-Folder $page))"
Push-Button $page 'Next'
$page = Wait-Page 'Create a shortcut'
Assert-That (Test-Ticked $page 'In the Start menu') 'the Start menu shortcut is ticked'
Assert-That (-not (Test-Ticked $page 'On the desktop')) 'the desktop shortcut is not ticked'
Push-Button $page 'Next'
Push-Button (Wait-Page 'Click Install to start') 'Install'
$page = Wait-Page 'Setup is finished' '' 600
Push-Button $page 'Open Kestrel now'
Push-Button $page 'Finish'
Wait-Wizard $setup
Assert-Installed $folder
Assert-That (Test-Path -LiteralPath $startMenu) 'the Start menu shortcut is there'
Assert-That (-not (Test-Path -LiteralPath $desktop)) 'no desktop shortcut was added'
Assert-That (-not (Test-Path -LiteralPath $programFolder)) "nothing was installed in $programFolder"
Assert-That (-not (Get-Process -Name 'Kestrel' -ErrorAction SilentlyContinue)) 'Kestrel does not open when the box is cleared'

Invoke-Silent @('/x', @(Get-KestrelEntry)[0].ProductCode) 'uninstall.log'
Assert-Removed $folder

Write-Host "`nSetup wizard test passed."
