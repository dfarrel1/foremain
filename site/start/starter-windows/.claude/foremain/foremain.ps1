# The keeper of foremain's starter kit for Windows: it saves, lists and brings back the versions of one small
# website, for a person who does not program. Part of foremain (site/start in its repository), under foremain's
# licence: MIT or Apache-2.0. foremain.sh does the same on a Mac and on Linux, with the same steps and words.
#
#   foremain.ps1 start            show the board and keep the first version
#   foremain.ps1 save "<name>"    keep the website as it is now, under this name
#   foremain.ps1 list             the kept versions, newest first
#   foremain.ps1 back <number>    put a kept version back; what was there is kept first
#   foremain.ps1 send             one file with the page and its pictures inside
#   foremain.ps1 changed          tell the open board that the page is different
#
# It needs nothing but the PowerShell that every Windows has (5.1 or newer). Versions are plain folders in
# "Saved versions": each one opens by itself with a double click. A page that is replaced is kept in
# .claude/foremain/replaced. FOREMAIN_OPEN names another program to show files with; tests set it.
# This file holds plain ASCII only: PowerShell 5.1 would read anything else wrongly.
param([string]$step = '', [string]$what = '')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$plain = New-Object System.Text.UTF8Encoding $false
try { [Console]::OutputEncoding = $plain } catch { }
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$site = Join-Path $root 'Website'
$kept = Join-Path $root 'Saved versions'
$state = Join-Path $root '.claude/foremain'
$fixed = [Globalization.CultureInfo]::InvariantCulture
foreach ($d in $kept, (Join-Path $state 'replaced')) { [void][IO.Directory]::CreateDirectory($d) }

function Clean([string]$s) {
    $s = ($s -replace '[\x00-\x1f/\\:"<>&*?|]', ' ') -replace ' +', ' '
    if ($s.Length -gt 60) { $s = $s.Substring(0, 60) }
    if ($s.Length -and [char]::IsHighSurrogate($s[$s.Length - 1])) { $s = $s.Substring(0, $s.Length - 1) }
    ($s -replace '^[ .]+', '') -replace '[ .]+$', ''
}
function Clock { (Get-Date).ToString('HH:mm', $fixed) }
function Write-Text([string]$path, [string]$s) { [IO.File]::WriteAllText($path, $s, $plain) }
function Read-Text([string]$path) { if ([IO.File]::Exists($path)) { [IO.File]::ReadAllText($path, $plain).Trim() } else { '' } }

# the kept versions, oldest first
function Get-Versions {
    [IO.Directory]::GetDirectories($kept) | ForEach-Object {
        $leaf = [IO.Path]::GetFileName($_)
        if ($leaf -match '^(\d\d+) (.+)$') {
            [pscustomobject]@{ N = $Matches[1]; Name = $Matches[2]; Path = $_; When = (Read-Text (Join-Path $_ '.saved')) }
        }
    } | Sort-Object { [int]$_.N }
}

# the files of a page, as paths inside its folder; what the system adds by itself does not count
function Get-PageFiles([string]$dir) {
    [IO.Directory]::GetFiles($dir, '*', [IO.SearchOption]::AllDirectories) | ForEach-Object {
        $r = $_.Substring($dir.Length + 1)
        if (@('.saved', '.DS_Store', 'desktop.ini', 'Thumbs.db') -notcontains [IO.Path]::GetFileName($r)) { $r }
    } | Sort-Object
}
function Test-Same([string]$a, [string]$b) {
    $x = @(Get-PageFiles $a); $y = @(Get-PageFiles $b)
    if (($x -join '|') -cne ($y -join '|')) { return $false }
    foreach ($r in $x) {
        $p = Join-Path $a $r; $q = Join-Path $b $r
        if ((New-Object IO.FileInfo $p).Length -ne (New-Object IO.FileInfo $q).Length) { return $false }
        if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($p)) -cne [Convert]::ToBase64String([IO.File]::ReadAllBytes($q))) { return $false }
    }
    $true
}

# the version that is on the page now: the one last put there if it still fits, else any that fits
function Get-Current {
    $last = Read-Text (Join-Path $state 'now')
    $found = $null
    foreach ($v in Get-Versions) {
        if (Test-Same $site $v.Path) { $found = $v; if ($v.N -eq $last) { break } }
    }
    $found
}

function Copy-Page([string]$from, [string]$to) {
    [void][IO.Directory]::CreateDirectory($to)
    foreach ($d in [IO.Directory]::GetDirectories($from, '*', [IO.SearchOption]::AllDirectories)) {
        [void][IO.Directory]::CreateDirectory((Join-Path $to $d.Substring($from.Length + 1)))
    }
    foreach ($r in Get-PageFiles $from) { [IO.File]::Copy((Join-Path $from $r), (Join-Path $to $r), $true) }
}

# what the board reads
function Update-Board {
    $c = Get-Current
    $n = ''; if ($c) { $n = $c.N }
    $s = 'window.BOARD={stamp:"' + [DateTime]::UtcNow.Ticks + '-' + $PID + '",now:"' + $n + '",versions:['
    foreach ($v in Get-Versions) { $s += '{n:"' + $v.N + '",name:"' + $v.Name + '",when:"' + $v.When + '"},' }
    Write-Text (Join-Path $state 'board.js') ($s + "]};`n")
}

function Save-Page([string]$name) {
    $c = Get-Current
    if ($c) { "Nothing is different since `"$($c.Name)`", so nothing new was saved."; return }
    $n = 1
    $all = @(Get-Versions)
    if ($all.Count) { $n = [int]$all[-1].N + 1 }
    $n = $n.ToString('00', $fixed)
    $to = Join-Path $kept "$n $name"
    Copy-Page $site $to
    $t = Clock
    Write-Text (Join-Path $to '.saved') "$t`n"
    Write-Text (Join-Path $state 'now') "$n`n"
    "Saved as `"$name`" at $t. Its number, for you only: $n."
}

# show a file or folder the way a double click would
function Show-It([string]$path, [switch]$inFolder) {
    try {
        if ($env:FOREMAIN_OPEN) { & $env:FOREMAIN_OPEN $path }
        elseif ($inFolder) { Start-Process -FilePath 'explorer.exe' -ArgumentList ('/select,"' + $path + '"') }
        else { Start-Process -FilePath $path }
        $true
    } catch { $false }
}

# the page as one file: its style sheets, scripts and pictures are put inside
$types = @{ jpg = 'image/jpeg'; jpeg = 'image/jpeg'; png = 'image/png'; gif = 'image/gif'; webp = 'image/webp'
    svg = 'image/svg+xml'; avif = 'image/avif'; woff2 = 'font/woff2'; woff = 'font/woff'; ttf = 'font/ttf' }
# a file of this folder, or nothing: no address on the internet, no way out of the folder
function Get-Inside([string]$ref) {
    $r = [Uri]::UnescapeDataString(($ref -replace '[?#].*$', ''))
    if ($r -eq '' -or $r -match '^([a-z][a-z0-9+.-]*:|[/\\])' -or $r -match '(^|[/\\])\.\.([/\\]|$)') { return $null }
    $p = Join-Path $site $r
    if ([IO.File]::Exists($p)) { $p } else { $null }
}
function Get-Data([string]$ref) {
    if ($ref -notmatch '\.([A-Za-z0-9]+)([?#].*)?$') { return $null }
    $type = $types[$Matches[1].ToLowerInvariant()]
    $p = Get-Inside $ref
    if (-not $type -or -not $p) { return $null }
    "data:$type;base64," + [Convert]::ToBase64String([IO.File]::ReadAllBytes($p))
}
function Get-OneFile {
    $html = [IO.File]::ReadAllText((Join-Path $site 'index.html'), $plain)
    $html = [regex]::Replace($html, '(?i)<link\b[^>]*\brel=["'']?stylesheet["'']?[^>]*>', {
            param($m)
            $p = $null
            if ($m.Value -match '\bhref=["'']([^"'']+)["'']') { $p = Get-Inside $Matches[1] }
            if ($p) { "<style>`n" + [IO.File]::ReadAllText($p, $plain) + "`n</style>" } else { $m.Value }
        })
    $html = [regex]::Replace($html, '(?i)<script\b([^>]*)\bsrc=["'']([^"'']+)["'']([^>]*)>\s*</script>', {
            param($m)
            $p = Get-Inside $m.Groups[2].Value
            if ($p) { '<script' + $m.Groups[1].Value + $m.Groups[3].Value + ">`n" + [IO.File]::ReadAllText($p, $plain) + "`n</script>" } else { $m.Value }
        })
    $html = [regex]::Replace($html, 'url\(\s*(["'']?)([^"'')]+)\1\s*\)', {
            param($m)
            $d = Get-Data $m.Groups[2].Value
            if ($d) { "url($d)" } else { $m.Value }
        })
    [regex]::Replace($html, '(?i)(\b(?:src|poster)=)(["''])([^"'']+)\2', {
            param($m)
            $d = Get-Data $m.Groups[3].Value
            if ($d) { $m.Groups[1].Value + $m.Groups[2].Value + $d + $m.Groups[2].Value } else { $m.Value }
        })
}

switch -CaseSensitive ($step) {
    'start' {
        if (-not @(Get-Versions).Count) { Save-Page 'First version' }
        Update-Board
        if (Show-It (Join-Path $root 'Board.html')) { 'The board is open in the browser. It follows every change by itself.' }
        else { 'The board is the file Board.html in this folder. Ask them to open it with a double click.' }
    }
    'save' {
        $name = Clean $what
        if (-not $name) { 'Say the name of the version: save "Warm and calm"'; exit 2 }
        Save-Page $name
        Update-Board
    }
    'list' {
        $c = Get-Current
        $all = @(Get-Versions); [Array]::Reverse($all)
        foreach ($v in $all) {
            $mark = ''; if ($c -and $v.N -eq $c.N) { $mark = '  (on the page now)' }
            "$($v.N)  $($v.Name), saved at $($v.When)$mark"
        }
        if (-not $c) { 'The page now has changes that are not saved yet.' }
    }
    'back' {
        if ($what -notmatch '^\d{1,6}$') { 'Say the number of the version: back 1'; exit 2 }
        $from = Get-Versions | Where-Object { [int]$_.N -eq [int]$what } | Select-Object -First 1
        if (-not $from) { "There is no version with the number $what."; exit 2 }
        if (-not (Get-Current)) { Save-Page 'Changes you had not saved' }
        $aside = Join-Path $state ('replaced/' + (Get-Date).ToString('yyyyMMdd-HHmmss', $fixed) + "-$PID")
        # Windows does not let a folder move while a window shows it, so the files change one by one, after a copy
        Copy-Page $site $aside
        Copy-Page $from.Path $site
        $wanted = @(Get-PageFiles $from.Path)
        foreach ($r in Get-PageFiles $site) { if ($wanted -cnotcontains $r) { [IO.File]::Delete((Join-Path $site $r)) } }
        Write-Text (Join-Path $state 'now') "$($from.N)`n"
        Update-Board
        "`"$($from.Name)`" is on the page again. Every other version is still saved."
    }
    'send' {
        $c = Get-Current
        $label = 'now'; if ($c) { $label = $c.Name }
        $dir = Join-Path $root 'To send'
        [void][IO.Directory]::CreateDirectory($dir)
        $leaf = [IO.Path]::GetFileName($root) + " - $label.html"
        Write-Text (Join-Path $dir $leaf) (Get-OneFile)
        "One file, ready to send: To send/$leaf"
        [void](Show-It (Join-Path $dir $leaf) -inFolder)
    }
    'changed' { Update-Board }
    default {
        'foremain.ps1 start | save "<name>" | list | back <number> | send'
        exit 2
    }
}
