# check-windows.ps1: walks the Windows starter folder the way its reader does, from the zip they download.
# It runs in CI on Windows, with the PowerShell 5.1 that every Windows has. Exit 0 when all is well.
# Plain ASCII only, for PowerShell 5.1.
$ErrorActionPreference = 'Stop'
$shell = 'powershell'
$ue = [string][char]0xfc
$base = Join-Path ([IO.Path]::GetTempPath()) ("starter O'Br$($ue)n " + [guid]::NewGuid().ToString('N').Substring(0, 8))
$home1 = Join-Path $base 'Oak Street Bakery'
[void][IO.Directory]::CreateDirectory($home1)
Add-Type -AssemblyName System.IO.Compression.FileSystem  # no-personal: allow (a part of Windows)
[IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $PSScriptRoot 'bakery-windows.zip'), $home1)
Set-Location -LiteralPath $home1
$env:CLAUDE_PROJECT_DIR = $home1
$env:FOREMAIN_OPEN = Join-Path $base 'opened.ps1'
[IO.File]::WriteAllText($env:FOREMAIN_OPEN, 'param($p) [IO.File]::AppendAllText((Join-Path $PSScriptRoot "opened.txt"), "$p`n")')
$script:wrong = 0
$script:done = 0
function Is([string]$what, [bool]$ok) {
    $script:done++
    if (-not $ok) { $script:wrong++; Write-Host "WRONG: $what" }
}
function Keeper { (& $shell -NoProfile -ExecutionPolicy Bypass -File .claude/foremain/foremain.ps1 @args) -join "`n" }
function Tree([string]$dir) {
    (Get-ChildItem -LiteralPath $dir -Recurse -File -Force | Sort-Object FullName | ForEach-Object {
        $_.FullName.Substring($dir.Length) + ' ' + (Get-FileHash -LiteralPath $_.FullName).Hash }) -join "`n"
}
$page = Join-Path $home1 'Website/index.html'
$board = Join-Path $home1 '.claude/foremain/board.js'
$first = [IO.File]::ReadAllText($page)

# start, change, save, back, bring back, send
Is 'start speaks of the board' ((Keeper start) -match 'The board is open')
Is 'start opens the board' ([IO.File]::ReadAllText((Join-Path $base 'opened.txt')) -match 'Board\.html')
Is 'the first version is kept' ([IO.File]::ReadAllText((Join-Path $home1 'Saved versions/01 First version/index.html')) -ceq $first)
Is 'the board knows the first version' ([IO.File]::ReadAllText($board) -match 'now:"01",versions:\[\{n:"01",name:"First version",when:"\d\d:\d\d"\},\]')
Is 'nothing new is not saved' ((Keeper save 'Again') -match 'nothing new was saved')
$second = $first.Replace('#1d5fa8', '#8a4b20')
[IO.File]::WriteAllText($page, $second)
[IO.File]::WriteAllText((Join-Path $home1 'Website/extra.css'), 'h1 { color: red }')
[void](Keeper changed)
Is 'the board sees a change' ([IO.File]::ReadAllText($board) -match 'now:"",')
Is 'a name is kept, letters too' ((Keeper save "Warm, for O'Br$($ue)n: a/b?") -match "Saved as `"Warm, for O'Br$($ue)n a b`"")
$before = Tree (Join-Path $home1 'Saved versions')
Is 'back speaks' ((Keeper back 1) -match '"First version" is on the page again')
Is 'back brings the page' ([IO.File]::ReadAllText($page) -ceq $first)
Is 'back leaves no other file' (-not [IO.File]::Exists((Join-Path $home1 'Website/extra.css')))
[void](Keeper back 02)
Is 'the second comes back' (([IO.File]::ReadAllText($page) -ceq $second) -and [IO.File]::Exists((Join-Path $home1 'Website/extra.css')))
Is 'saved versions are unchanged' ((Tree (Join-Path $home1 'Saved versions')) -ceq $before)
[IO.File]::WriteAllText($page, $first.Replace('#1d5fa8', '#222222'))
Is 'unsaved work is kept before going back' ((Keeper back 1) -match 'Changes you had not saved')
Is 'list, newest first' ((Keeper list) -match '\A03  Changes you had not saved, saved at \d\d:\d\d\n02  .*\n01  First version, saved at \d\d:\d\d  \(on the page now\)\z')
Is 'no such version' ((Keeper back 99) -match 'There is no version')
[void](Keeper send)
$sent = [IO.File]::ReadAllText((Join-Path $home1 'To send/Oak Street Bakery - First version.html'))
Is 'the sent file holds its picture' (($sent -match 'src="data:image/jpeg;base64,') -and ($sent -notmatch 'src="bakery\.jpg"'))

# the guard: 0 lets a step go on, 2 refuses it
function Guard($step) {
    $json = $step; if ($step -isnot [string]) { $json = @{ tool_input = $step } | ConvertTo-Json -Compress }
    $i = New-Object Diagnostics.ProcessStartInfo $shell, '-NoProfile -ExecutionPolicy Bypass -File .claude/foremain/guard.ps1'
    $i.UseShellExecute = $false; $i.RedirectStandardInput = $true; $i.RedirectStandardError = $true; $i.RedirectStandardOutput = $true
    $i.WorkingDirectory = $home1
    $p = [Diagnostics.Process]::Start($i)
    $b = (New-Object Text.UTF8Encoding $false).GetBytes($json)
    $p.StandardInput.BaseStream.Write($b, 0, $b.Length); $p.StandardInput.Close()
    [void]$p.StandardOutput.ReadToEnd(); [void]$p.StandardError.ReadToEnd(); $p.WaitForExit()
    $p.ExitCode
}
$k = 'powershell -NoProfile -ExecutionPolicy Bypass -File .claude/foremain/foremain.ps1 '
$rq = [string][char]0x201d; $rs = [string][char]0x2019
foreach ($c in 'start', 'list', 'back 2', 'send', 'save "Warm and calm"', "save 'Big photo'", 'save "Miller''s bakery"', "save `"M$($ue)ller`"") {
    Is "lets through: $c" ((Guard @{ command = $k + $c }) -eq 0)
}
foreach ($c in 'Remove-Item -Recurse .', 'rm -rf .', 'ls', ($k + 'changed'), ($k + 'list; rm x'), ($k + "list`nrm x"), ($k + 'list | iex'),
    ($k + 'back 1 > Board.html'), ($k + 'save "$(rm x)"'), ($k + 'save "`$x"'), ($k + "save `"a$rq; rm x; `"b`""), ($k + "save 'a$rs; rm x; 'b'"),
    ($k + 'save a,b'), ($k + 'save (rm x)'), "cd ..; $($k)list", 'git clean -fdx', 'cmd /c rd /s /q .', ($k.Replace('.claude', '../.claude') + 'list')) {
    Is "refuses: $c" ((Guard @{ command = $c }) -eq 2)
}
foreach ($f in $page, 'Website/index.html', './Website/a.css', 'Website\a.css', $page.Replace('/', '\')) { Is "may change $f" ((Guard @{ file_path = $f }) -eq 0) }
foreach ($f in "$home1/Website/../Saved versions/01 First version/index.html", "$home1\Website\..\Board.html", "$home1/Board.html", 'Website/.. /Board.html',
    "$home1/Saved versions/01 First version/index.html", "$home1/.claude/settings.json", 'C:\Windows\win.ini', '//server/share/x', "$home1/Website",
    'Website/index.html:x', 'Website\...\Board.html') { Is "may not change $f" ((Guard @{ file_path = $f }) -eq 2) }
foreach ($j in 'not json', '', '{}', '{"tool_input":{}}') { Is "refuses: $j" ((Guard $j) -eq 2) }

Write-Host "$script:done checks, $script:wrong wrong, PowerShell $((& $shell -NoProfile -Command '$PSVersionTable.PSVersion.ToString()'))"
if ($script:wrong) { exit 1 }
