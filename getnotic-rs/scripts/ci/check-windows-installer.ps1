# Installs the built Windows installer silently for the current user, checks
# what it put in place, then uninstalls it and checks it cleaned up.
#   pwsh scripts/ci/check-windows-installer.ps1 dist\GetNotic-<version>-windows-x86_64-setup.exe
param([Parameter(Mandatory = $true)][string]$Setup)
$ErrorActionPreference = 'Stop'

$app = Join-Path $env:LOCALAPPDATA 'Programs\GetNotic'
$shortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\GetNotic.lnk'
$tmp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$log = Join-Path $tmp 'getnotic-setup.log'

$p = Start-Process (Resolve-Path $Setup).Path -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$log" -Wait -PassThru
if ($p.ExitCode -ne 0) { Get-Content $log -ErrorAction SilentlyContinue; throw "setup exited with $($p.ExitCode)" }

foreach ($file in 'getnotic.exe', 'getnotic-cli.exe', 'getnotic.ico', 'LICENSE.txt', 'THIRD_PARTY_NOTICES.md', 'LICENSES\rust-crates.md', 'LICENSES\Apache-2.0.txt', 'vc-runtime\msvcp140.dll', 'vc-runtime\vcruntime140.dll', 'vc-runtime\vcruntime140_1.dll') {
  if (-not (Test-Path (Join-Path $app $file))) { throw "the installer did not install $file" }
}
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class GetNoticResourceCheck {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  private static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);

  [DllImport("kernel32.dll", EntryPoint = "FindResourceW", SetLastError = true)]
  private static extern IntPtr FindResource(IntPtr module, IntPtr name, IntPtr type);

  [DllImport("kernel32.dll", SetLastError = true)]
  private static extern bool FreeLibrary(IntPtr module);

  public static bool HasApplicationIcon(string path) {
    IntPtr module = LoadLibraryEx(path, IntPtr.Zero, 0x00000002);
    if (module == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
    try { return FindResource(module, new IntPtr(1), new IntPtr(14)) != IntPtr.Zero; }
    finally { FreeLibrary(module); }
  }
}
'@
if (-not [GetNoticResourceCheck]::HasApplicationIcon((Join-Path $app 'getnotic.exe'))) {
  throw 'the installed getnotic.exe has no application icon resource'
}
if (-not (Test-Path $shortcut)) { throw 'no Start menu shortcut' }
$shortcutIcon = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).IconLocation
if ($shortcutIcon -notlike "$(Join-Path $app 'getnotic.ico')*") { throw "the Start menu shortcut uses '$shortcutIcon' instead of getnotic.ico" }
$folder = (New-Object -ComObject Shell.Application).NameSpace((Split-Path $shortcut))
$appId = $folder.ParseName('GetNotic.lnk').ExtendedProperty('System.AppUserModel.ID')
if ($appId -ne 'com.getnotic.desktopapp') { throw "the shortcut's app id is '$appId'" }

$entry = Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' |
  ForEach-Object { Get-ItemProperty $_.PSPath } |
  Where-Object { $_.DisplayName -eq 'GetNotic' } | Select-Object -First 1
if (-not $entry) { throw 'no Installed apps entry' }
Write-Output "Installed GetNotic $($entry.DisplayVersion) in $app"

& (Join-Path $app 'getnotic-cli.exe') --help | Out-Null
if ($LASTEXITCODE -ne 0) { throw "getnotic-cli --help exited with $LASTEXITCODE" }

# An in-place update can add license texts the installer didn't install.
Set-Content -Path (Join-Path $app 'LICENSES\added-by-update.txt') -Value 'added'
Set-Content -Path (Join-Path $app 'vc-runtime\added-by-update.dll') -Value 'added'

$uninstaller = $entry.UninstallString.Trim('"')
Start-Process $uninstaller -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait | Out-Null
# The uninstaller finishes from a copy of itself in TEMP; wait for it.
$deadline = (Get-Date).AddSeconds(60)
$left = { (Test-Path (Join-Path $app 'getnotic.exe')) -or (Test-Path (Join-Path $app 'LICENSES')) -or (Test-Path (Join-Path $app 'vc-runtime')) }
while ((& $left) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 1 }
if (Test-Path (Join-Path $app 'getnotic.exe')) { throw 'uninstalling left getnotic.exe behind' }
if (Test-Path $shortcut) { throw 'uninstalling left the Start menu shortcut behind' }
if (Test-Path (Join-Path $app 'LICENSES')) { throw 'uninstalling left the LICENSES folder behind' }
if (Test-Path (Join-Path $app 'vc-runtime')) { throw 'uninstalling left the vc-runtime folder behind' }
Write-Output 'Install and uninstall checks passed'
