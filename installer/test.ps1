# Installs the package without a window, tries an update that fails, updates it
# while Latch runs, and removes it. `$Newer` is the same package with a higher
# version. Refuses to touch a Latch that is installed already.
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
function Invoke-Installer([string[]]$Arguments, [int]$Expected = 0) {
    $log = "$env:TEMP\latch-installer-test.log"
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
# Makes a copy of a package that fails when all new files are in place.
function New-Broken([string]$From, [string]$To) {
    Copy-Item $From $To -Force
    $windows = New-Object -ComObject WindowsInstaller.Installer
    $database = $windows.OpenDatabase($To, 1)
    # 1058 runs a program during the installation and checks how it ends.
    foreach ($row in
        'INSERT INTO `CustomAction` (`Action`, `Type`, `Source`, `Target`) VALUES (''Fail'', 1058, ''INSTALLFOLDER'', ''cmd.exe /c exit 1'')',
        'INSERT INTO `InstallExecuteSequence` (`Action`, `Sequence`) VALUES (''Fail'', 6599)') {
        $view = $database.OpenView($row)
        $null = $view.Execute()
        $null = $view.Close()
        $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($view)
    }
    $null = $database.Commit()
    # Windows cannot install a file that is still open.
    $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($database)
}

if (Get-Installed) { throw 'Latch is installed on this PC. Remove it first.' }
$Msi, $Newer = (Resolve-Path $Msi).Path, (Resolve-Path $Newer).Path
$programs = 'latch.exe', 'latch-settings.exe', 'latch-bench.exe'

Invoke-Installer '/i', "`"$Msi`"", "INSTALLFOLDER=`"$Folder`""
Assert-Programs 'after the installation'
$first = @(Get-Installed)
if ($first.Count -ne 1) { throw "Windows lists these versions: $first" }

# An update that fails must leave the old version as it was.
$broken = "$env:TEMP\latch-installer-test.msi"
New-Broken $Newer $broken
Invoke-Installer '/i', "`"$broken`"", "INSTALLFOLDER=`"$Folder`"" -Expected 1603
Remove-Item $broken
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
