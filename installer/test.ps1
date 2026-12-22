# Installs the package without a window, updates it while Latch runs, and removes
# it. `$Newer` is the same package with a higher version. Refuses to touch a
# Latch that is installed already.
param(
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Newer,
    [string]$Folder = "$env:TEMP\latch-installer-test"
)
$ErrorActionPreference = 'Stop'

# The versions of Latch that Windows knows.
function Get-Installed {
    $windows = New-Object -ComObject WindowsInstaller.Installer
    foreach ($product in $windows.ProductsEx('', '', 7)) {
        try {
            if ($product.InstallProperty('ProductName') -eq 'Latch') { $product.InstallProperty('VersionString') }
        } catch { }
    }
}
function Invoke-Installer([string[]]$Arguments) {
    $log = "$env:TEMP\latch-installer-test.log"
    $process = Start-Process msiexec -ArgumentList ($Arguments + '/qn', '/norestart', '/l*v', "`"$log`"") -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        Get-Content $log -Tail 60
        throw "msiexec $Arguments ended with $($process.ExitCode)"
    }
}

if (Get-Installed) { throw 'Latch is installed on this PC. Remove it first.' }
$Msi, $Newer = (Resolve-Path $Msi).Path, (Resolve-Path $Newer).Path
$programs = 'latch.exe', 'latch-settings.exe', 'latch-bench.exe'

Invoke-Installer '/i', "`"$Msi`"", "INSTALLFOLDER=`"$Folder`""
foreach ($program in $programs) {
    if (-not (Test-Path "$Folder\$program")) { throw "$program is missing" }
}
if (-not (Get-Installed)) { throw 'Windows does not list Latch' }

# An update over a running Latch must close it and need no restart.
"[save]`ndir = '$Folder'" | Set-Content "$Folder\test.toml"
Start-Process "$Folder\latch.exe" -ArgumentList '--config', "`"$Folder\test.toml`""
Start-Sleep 3
function Get-Running { @(Get-Process latch -ErrorAction SilentlyContinue | Where-Object Path -like "$Folder*").Count }
if (-not (Get-Running)) { throw 'Latch does not run' }
Invoke-Installer '/i', "`"$Newer`"", "INSTALLFOLDER=`"$Folder`""
if (Get-Running) { throw 'The update did not close Latch' }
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
