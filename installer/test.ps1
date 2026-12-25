# Installs the package without a window, tries an update that fails, updates it
# while Latch runs, and removes it. `$Newer` is the same package with a higher
# version, and `$Broken` is that one built with `-d Broken=yes`. Refuses to touch
# a Latch that is installed already.
param(
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Newer,
    [Parameter(Mandatory)][string]$Broken,
    [string]$Folder = "$env:TEMP\latch-installer-test"
)
$ErrorActionPreference = 'Stop'
$log = "$env:TEMP\latch-installer-test.log"

# The versions of Latch that Windows knows.
function Get-Installed {
    $windows = New-Object -ComObject WindowsInstaller.Installer
    foreach ($product in $windows.ProductsEx('', '', 7)) {
        try {
            if ($product.InstallProperty('ProductName') -eq 'Latch') { $product.InstallProperty('VersionString') }
        } catch { }
    }
}
function Invoke-Installer([string[]]$Arguments, [int]$Expected = 0) {
    $process = Start-Process msiexec -ArgumentList ($Arguments + '/qn', '/norestart', '/l*v', "`"$log`"") -Wait -PassThru
    if ($process.ExitCode -ne $Expected) {
        Get-Content $log -Tail 60
        throw "msiexec $Arguments ended with $($process.ExitCode)"
    }
}
function Assert-Programs([string]$When) {
    foreach ($program in $programs) {
        if (-not (Test-Path "$Folder\$program")) { throw "$program is missing $When" }
    }
}

if (Get-Installed) { throw 'Latch is installed on this PC. Remove it first.' }
$Msi, $Newer, $Broken = ($Msi, $Newer, $Broken | Resolve-Path).Path
$programs = 'latch.exe', 'latch-settings.exe', 'latch-bench.exe'

Invoke-Installer '/i', "`"$Msi`"", "INSTALLFOLDER=`"$Folder`""
Assert-Programs 'after the installation'
$first = @(Get-Installed)
if ($first.Count -ne 1) { throw "Windows lists these versions: $first" }

# An update that fails must leave the old version as it was.
Invoke-Installer '/i', "`"$Broken`"", "INSTALLFOLDER=`"$Folder`"" -Expected 1603
if (-not (Select-String '1722 2: Fail' $log -Quiet)) { throw 'The update failed before its end' }
Assert-Programs 'after an update that failed'
if ("$(Get-Installed)" -ne "$first") { throw "After an update that failed, Windows lists: $(Get-Installed)" }
"$first is still there after an update that failed"

# An update over a running Latch must close it and need no restart.
"[save]`ndir = '$Folder'" | Set-Content "$Folder\test.toml"
Start-Process "$Folder\latch.exe" -ArgumentList '--config', "`"$Folder\test.toml`""
Start-Sleep 3
function Get-Running { @(Get-Process latch -ErrorAction SilentlyContinue | Where-Object Path -like "$Folder*").Count }
if (-not (Get-Running)) { throw 'Latch does not run' }
Invoke-Installer '/i', "`"$Newer`"", "INSTALLFOLDER=`"$Folder`""
if (Get-Running) { throw 'The update did not close Latch' }
Assert-Programs 'after the update'
$installed = @(Get-Installed)
if ($installed.Count -ne 1) { throw "Windows lists these versions: $installed" }
"Updated to $installed"

Invoke-Installer '/x', "`"$Newer`""
foreach ($program in $programs) {
    if (Test-Path "$Folder\$program") { throw "$program is still there" }
}
if (Get-Installed) { throw 'Windows still lists Latch' }
Get-ChildItem $Folder -ErrorAction SilentlyContinue | Where-Object Name -in 'test.toml', 'latch.log' | Remove-Item
'The installer works.'
