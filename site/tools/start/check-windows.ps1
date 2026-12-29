# check-windows.ps1: walks the bakery folder the way a reader on Windows gets it, from the zip they download,
# with the PowerShell 5.1 that every Windows has. Needs Python 3. Exit 0 when all is well. Plain ASCII only.
$ErrorActionPreference = 'Stop'
$ue = [string][char]0xfc
$base = Join-Path ([IO.Path]::GetTempPath()) ("starter O'Br$($ue)n " + [guid]::NewGuid().ToString('N').Substring(0, 8))
$folder = Join-Path $base 'Oak Street Bakery'
[void][IO.Directory]::CreateDirectory($folder)
Add-Type -AssemblyName System.IO.Compression.FileSystem  # no-personal: allow (a part of Windows)
$zip = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../../start/bakery-windows.zip'))
[IO.Compression.ZipFile]::ExtractToDirectory($zip, $folder)
$env:FOREMAIN_OPEN = Join-Path $base 'opened.ps1'
[IO.File]::WriteAllText($env:FOREMAIN_OPEN, 'param($p) [IO.File]::AppendAllText((Join-Path $PSScriptRoot "opened.txt"), "$p`n")')
$env:PYTHONUTF8 = '1'
& python -I (Join-Path $PSScriptRoot 'checkkit.py') $folder ps
$wrong = $LASTEXITCODE
if (-not (Test-Path -LiteralPath (Join-Path $base 'opened.txt'))) { Write-Host 'WRONG: the board was not opened'; $wrong = 1 }
exit $wrong
