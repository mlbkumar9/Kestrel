# Installing on Windows

This guide shows every page of Kestrel Setup. Back to the [README](../../README.md). For the other downloads and silent installs, see [Installation](../INSTALLATION.md).

## Before you start

- You need 64-bit Windows 11. Setup also accepts Windows 10 version 1903 or later, where Kestrel is untested.
- Download `Kestrel-v4.3.0-windows-x64-setup.exe` from the [v4.3.0 release](https://github.com/mlbkumar9/Kestrel/releases/tag/v4.3.0).
- FFmpeg and MKVToolNix are inside the file. Setup downloads nothing.

The file is not signed. If Windows shows "Windows protected your PC", choose **More info**, then **Run anyway**. You can first compare the file with `SHA256SUMS.txt` from the same release: run `Get-FileHash <file>` in PowerShell.

## Install Kestrel

1. Open the file. The first page shows what Kestrel does and the tools that come with it.

   ![First page of Kestrel Setup, with four feature cards and the included tools](../images/setup/welcome.png)

2. Read the licences, tick **I accept the licence terms** and choose **Next**.

   ![Licence page with the MIT licence of Kestrel](../images/setup/licence.png)

3. Choose the folder and the shortcuts. The page shows how much space Kestrel needs and how much is free.

   ![Folder and shortcuts page, set to C:\Program Files\Kestrel with a Start menu shortcut](../images/setup/folder-and-shortcuts.png)

4. Choose **Install** and approve the question from Windows. It can say that the publisher is unknown.
5. Choose **Finish**. Kestrel opens if **Open Kestrel now** is ticked.

   ![Last page, saying that Kestrel is ready](../images/setup/finished.png)

You can cancel on every page before the last one. If you stop during the install, Setup puts everything back as it was.

## Update an older Kestrel

Open the new setup file. You do not need to remove the old version. Setup finds it, suggests the same folder and replaces it. Your settings and presets are in `%APPDATA%\kestrel` and are kept.

![First page when Kestrel 4.2.0 is installed](../images/setup/update.png)

If Kestrel is open, Setup asks you to close it first.

## Repair or remove

Open the setup file of the installed version again.

![Page with the choices Repair and Remove](../images/setup/repair-or-remove.png)

You can also remove Kestrel in Windows **Settings**, **Apps**, **Installed apps**. Settings and presets stay in `%APPDATA%\kestrel` until you delete that folder.
