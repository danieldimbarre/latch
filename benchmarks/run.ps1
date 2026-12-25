# Measures this computer and writes a new file to benchmarks\results.
param(
    # Where clips would be saved. The drive is what counts.
    [Parameter(Mandatory)][string]$Folder,
    # Size of the clip in the copy test. Eleven times as much is written.
    [int]$Megabytes = 512,
    # Folder with the three programs. They are built if it is missing.
    [string]$Programs
)
$ErrorActionPreference = 'Stop'
# What the programs print.
[Console]::OutputEncoding = [Text.Encoding]::UTF8

if (Get-Process latch, obs64 -ErrorAction SilentlyContinue) {
    throw 'Close Latch and OBS first. They use the same encoder and drive.'
}
# New-Item refuses the root of a drive. A backslash at the end of any other
# folder would reach the programs as a quote.
if ($Folder -match '^[a-z]:\\?$') { $Folder = $Folder.Substring(0, 2) + '\' }
else { $Folder = (New-Item -ItemType Directory -Force $Folder).FullName }
$root = Split-Path $PSScriptRoot
if (-not $Programs) {
    cargo build --release --manifest-path "$root\Cargo.toml" -p latch-bench --bins --examples
    if ($LASTEXITCODE) { throw 'The build failed' }
}
function Invoke-Program([string]$Name, [string[]]$Arguments) {
    $places = if ($Programs) { $Programs } else { "$root\target\release", "$root\target\release\examples" }
    $path = $places | ForEach-Object { Join-Path $_ "$Name.exe" } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $path) { throw "$Name.exe is missing" }
    Write-Host "$Name ..."
    $output = & $path @Arguments
    if ($LASTEXITCODE) { throw "$Name failed" }
    $output
}

$letter = (Get-Item $Folder).PSDrive.Name
# Windows does not know what is behind a network drive.
$drive = try { Get-Partition -DriveLetter $letter | Get-Disk | Get-PhysicalDisk | Select-Object -First 1 } catch {}
$drive = if ($drive) { "$($drive.FriendlyName), $($drive.BusType) $($drive.MediaType), $([int]($drive.Size / 1e9)) GB" } else { 'unknown' }
$processor = Get-CimInstance Win32_Processor | Select-Object -First 1
$system = Get-CimInstance Win32_OperatingSystem
$memory = (Get-CimInstance Win32_PhysicalMemory | Measure-Object Capacity -Sum).Sum / 1GB
# Not the virtual ones of remote control programs.
$cards = @(Get-CimInstance Win32_VideoController | Where-Object PNPDeviceID -like 'PCI\*')
function Get-ShortName([string]$Name) {
    ($Name -replace '\((R|TM|C)\)|\bwith .*|\bGraphics\b|\bCPU\b.*|\b\d+-Core Processor\b' -replace '\s+', ' ').Trim()
}

$report = @(
    "# $(Get-ShortName $processor.Name), $(($cards | ForEach-Object { Get-ShortName $_.Name }) -join ', ')"
    ''
    '| | |'
    '|---|---|'
    "| Processor | $($processor.Name.Trim()) |"
    "| Memory | $memory GB |"
    $cards | ForEach-Object {
        "| Graphics card | $($_.Name), driver $($_.DriverVersion) |"
        if ($_.CurrentRefreshRate) {
            "| Monitor | $($_.CurrentHorizontalResolution)x$($_.CurrentVerticalResolution) at $($_.CurrentRefreshRate) Hz |"
        }
    }
    "| System | $($system.Caption), build $($system.BuildNumber) |"
    "| Drive of the clips | $drive |"
    "| Date | $(Get-Date -Format 'yyyy-MM-dd') |"
    ''
    '## Encoders'
    ''
    'The time per frame is processor time. The last two columns are measured next to an artificial game that uses the whole graphics card.'
    # The usual picture, ten bits, and the colour of every pixel.
    foreach ($options in @(), @('--ten-bit'), @('--full-colour', '--maximum')) {
        ''
        '```'
        Invoke-Program latch-bench ($options + $Folder) | Where-Object { $_ -and $_ -notmatch '^\s*\d+ % ' }
        '```'
    }
    ''
    '## Saving a clip'
    ''
    Invoke-Program save $Folder, $Megabytes, 2
    ''
    '## The buffer'
    ''
    Invoke-Program ring
)

$name = ($report[0].ToLower() -replace '[^a-z0-9]+', '-').Trim('-')
$results = New-Item -ItemType Directory -Force "$PSScriptRoot\results"
$path = "$results\$name.md"
for ($n = 2; Test-Path $path; $n++) { $path = "$results\$name-$n.md" }
# Windows PowerShell would add a byte order mark.
[IO.File]::WriteAllText($path, ($report | Out-String -Width 4096).Replace("`r`n", "`n").TrimEnd() + "`n")
"Written to $path"
