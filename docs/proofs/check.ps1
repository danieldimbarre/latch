# Checks every proof, and that the models still come to what expected.txt says.
# With -Update it writes that file again.
param([switch]$Update)
$ErrorActionPreference = 'Stop'

$out = Join-Path $env:TEMP 'latch-proofs'
$null = New-Item -ItemType Directory -Force $out
$usual = 'propext', 'Classical.choice', 'Quot.sound'
$wrong = @()

foreach ($file in Get-ChildItem $PSScriptRoot -Filter *.lean) {
    if ($file.Name -eq 'Expected.lean') { continue }
    $text = lean -R $PSScriptRoot -o "$out\$($file.BaseName).olean" $file.FullName | Out-String
    $passed = $LASTEXITCODE -eq 0
    foreach ($list in [regex]::Matches($text, 'axioms: \[([^\]]*)\]')) {
        $others = $list.Groups[1].Value -split ',\s*' | Where-Object { $_ -notin $usual }
        if ($others) { $passed = $false }
    }
    if ($passed) {
        "ok      $($file.Name)"
    } else {
        "wrong   $($file.Name)`n$text"
        $wrong += $file.Name
    }
}

$env:LEAN_PATH = $out
$lines = @(lean --run "$PSScriptRoot\Expected.lean")
$expected = "$PSScriptRoot\expected.txt"
if ($LASTEXITCODE -ne 0) {
    "wrong   Expected.lean`n$($lines | Out-String)"
    $wrong += 'Expected.lean'
} elseif ($Update) {
    [IO.File]::WriteAllText($expected, ($lines -join "`n") + "`n")
    "written expected.txt"
} elseif (Compare-Object $lines (Get-Content $expected) -SyncWindow 0) {
    "wrong   expected.txt: the models come to other results"
    $wrong += 'expected.txt'
} else {
    "ok      expected.txt"
}
if ($wrong) { throw "$($wrong.Count) wrong" }
