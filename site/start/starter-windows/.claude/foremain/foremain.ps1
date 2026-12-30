# foremain.ps1: the foreman's rules for this folder on Windows. foremain.pl does the same on a Mac and on Linux; its
# head says what each step is for.
#   from Claude's own events:   said, guard, handed, end
#   run by Claude:              start, pick <piece> <A|B>, back <number>, record
# Nothing is deleted: every state of the page stays in .claude/foremain/versions. FOREMAIN_OPEN names another program
# to show the board with; tests set it. Plain ASCII only, for PowerShell 5.1.
param([string]$step = '', [string]$one = '', [string]$two = '')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$plain = New-Object System.Text.UTF8Encoding $false
try { [Console]::OutputEncoding = $plain } catch { }
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$own = Join-Path $root '.claude/foremain'
$pieces = Join-Path $own 'pieces'
$kept = Join-Path $own 'versions'
$site = Join-Path $root 'Website'
$rulesFile = Join-Path $root 'Design rules.txt'
$log = Join-Path $own 'record.js'
$run = 'powershell -NoProfile -ExecutionPolicy Bypass -File .claude/foremain/foremain.ps1'
$any = [Text.RegularExpressions.RegexOptions]'IgnoreCase, Singleline'

function Read-Text([string]$path) { if ([IO.File]::Exists($path)) { [IO.File]::ReadAllText($path, $plain) } else { '' } }
function Join-Words([string]$s) { ($s -replace '\s+', ' ').Trim() }
function Stop-Step([string]$why) {
    [Console]::Error.WriteLine("foremain refused this step. Nothing was changed. $why")
    exit 2
}

# one step at a time where files change; the others wait
function Wait-Turn([string]$name = 'lock') {
    for ($i = 0; $i -lt 400; $i++) {
        try { return [IO.File]::Open((Join-Path $own $name), 'OpenOrCreate', 'ReadWrite', 'None') } catch [IO.IOException] { Start-Sleep -Milliseconds 25 }
    }
    throw 'The folder is busy.'
}

# whole or not at all: the board may read at any moment
function Write-Text([string]$path, [string]$s) {
    $new = "$path.new$PID"
    [IO.File]::WriteAllText($new, $s, $plain)
    for ($i = 0; ; $i++) {
        try {
            if ([IO.File]::Exists($path)) { [IO.File]::Replace($new, $path, [NullString]::Value) } else { [IO.File]::Move($new, $path) }
            return
        } catch [IO.IOException] { if ($i -ge 40) { throw }; Start-Sleep -Milliseconds 25 }
    }
}

# ---- the record: one line for each thing that happened ----
function Quote([string]$s) { ConvertTo-Json -Compress -InputObject $s }
function Add-Note([string]$kind, $more = @()) {
    $t = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $line = 'foremain({"t":' + $t + ',"kind":' + (Quote $kind)
    for ($i = 0; $i -lt $more.Count; $i += 2) {
        $v = $more[$i + 1]
        if ($v -is [Collections.IList]) { $v = '[' + ((@($v) | ForEach-Object { Quote $_ }) -join ',') + ']' } else { $v = Quote ([string]$v) }
        $line += ',' + (Quote $more[$i]) + ':' + $v
    }
    $turn = Wait-Turn 'record.lock'
    try {
        for ($i = 0; ; $i++) {
            try { [IO.File]::AppendAllText($log, "$line});`n", $plain); return } catch [IO.IOException] { if ($i -ge 40) { throw }; Start-Sleep -Milliseconds 25 }
        }
    } finally { $turn.Close() }
}
function Get-Record {
    foreach ($l in ((Read-Text $log) -split "`n")) {
        if ($l -match '\Aforemain\((.*)\);\r?\z') { $Matches[1] | ConvertFrom-Json }
    }
}

# ---- the design rules, a text the person can read and change ----
function Get-Rules([string]$from = $rulesFile) {
    $r = @{ order = @(); color = @{}; headlines = ''; text = ''; small = 16 }
    foreach ($l in ((Read-Text $from) -split '\r?\n')) {
        if ($l -cmatch '\A\s*([a-z]+)\s+(#[0-9a-fA-F]{6})\b') { $r.order += , @($Matches[1], $Matches[2].ToLower()); $r.color[$Matches[2].ToLower()] = 1 }
        elseif ($l -match '\A\s*(Headlines|Text)\s*:\s*(.+?)\s*\z') { $r[$Matches[1].ToLower()] = $Matches[2] }
        elseif ($l -match '\A\s*Smallest letters\s*:\s*([0-9]+)') { $r.small = [int]$Matches[1] }
    }
    $r
}
# what the person changed in the rules since the last page, for the board
function Get-Changes {
    $f = Join-Path (Join-Path $kept "$(Get-Last)") 'Design rules.txt'
    if (-not [IO.File]::Exists($f)) { return }
    $old = Get-Rules $f; $new = Get-Rules
    $was = @{}; foreach ($o in $old.order) { $was[$o[0]] = $o[1] }
    foreach ($o in $new.order) { if (-not $was[$o[0]]) { "new color $($o[0])" } elseif ($was[$o[0]] -cne $o[1]) { "$($o[0]) $($was[$o[0]]) $($o[1])" } }
    foreach ($k in 'headlines', 'text') { if ($old[$k] -cne $new[$k]) { "the typeface for $k" } }
    if ($old.small -ne $new.small) { "smallest letters $($new.small), before $($old.small)" }
}
$named = 'aqua|black|blue|brown|coral|crimson|cyan|darkblue|darkgray|darkgreen|darkgrey|darkred|dodgerblue|firebrick|gold|' +
    'goldenrod|gray|green|grey|indigo|ivory|khaki|lightblue|lightgray|lightgrey|lime|magenta|maroon|navy|olive|orange|' +
    'orangered|pink|purple|red|royalblue|salmon|sienna|silver|skyblue|steelblue|tan|teal|tomato|turquoise|violet|white|yellow'

# what in a piece goes against the rules, in words a designer uses
function Get-Wrong([string]$t) {
    $r = Get-Rules
    $w = New-Object Collections.Generic.List[string]
    $bad = { param($what) if (-not $w.Contains($what)) { $w.Add($what) } }
    $css = ''
    foreach ($m in [regex]::Matches($t, '<style[^>]*>(.*?)</style>', $any)) { $css += ';' + $m.Groups[1].Value }
    foreach ($m in [regex]::Matches($t, '\sstyle\s*=\s*(?:"([^"]*)"|''([^'']*)'')', $any)) { $css += ';' + $m.Groups[1].Value + $m.Groups[2].Value }
    foreach ($m in [regex]::Matches($t, '\s(?:bgcolor|color|fill|stroke)\s*=\s*["'']?([#\w]+)', $any)) { $css += ';color:' + $m.Groups[1].Value }
    $css = [regex]::Replace($css, '/\*.*?\*/', '', $any)
    foreach ($m in [regex]::Matches($css, '[:\s,(](#[0-9a-f]{3,8})\b', $any)) {
        $c = $m.Groups[1].Value.ToLower()
        if ($c.Length -eq 4) { $c = '#' + $c[1] + $c[1] + $c[2] + $c[2] + $c[3] + $c[3] }
        if (-not $r.color.ContainsKey($c)) { & $bad "color $c is not one of the bakery's colors" }
    }
    foreach ($m in [regex]::Matches($css, '(?:rgb|hsl|oklch|lab|lch|hwb)a?\([^)]*\)', $any)) { & $bad "color $($m.Value) is not one of the bakery's colors" }
    foreach ($m in [regex]::Matches($css, '(?:color|background|border[a-z-]*|fill|stroke|outline|shadow)\s*:([^;}]*)', $any)) {
        foreach ($k in [regex]::Matches($m.Groups[1].Value, "(?<![\w-])($named)(?![\w-])", $any)) { & $bad "color $($k.Value) is not one of the bakery's colors" }
    }
    $size = @{ 'px' = 1; 'pt' = 4 / 3; 'rem' = 16; 'em' = 16; '%' = .16 }
    foreach ($m in [regex]::Matches($css, 'font(-size|-family)?\s*:\s*([^;}]+)', $any)) {
        $which = $m.Groups[1].Value.ToLower(); $v = $m.Groups[2].Value
        if ($which -ne '-family') {
            $n = [regex]::Match($v, '(?<![\w.])([0-9]*\.?[0-9]+)(px|pt|rem|em|%)')
            if ($n.Success) {
                $px = [double]::Parse($n.Groups[1].Value, [Globalization.CultureInfo]::InvariantCulture) * $size[$n.Groups[2].Value]
                if ($px -lt $r.small - .01) { & $bad ('letters of ' + [int][Math]::Round($px) + ', and the smallest allowed is ' + $r.small) }
            }
        }
        $f = $null
        if ($which -eq '-family') { $f = $v }
        elseif ($which -eq '') { $n = [regex]::Match($v, '(?:px|pt|em|%)\S*\s+(.+)', $any); if ($n.Success) { $f = $n.Groups[1].Value } }
        if ($f -and $f -notmatch '\A\s*(?:var\(|inherit)') {
            $first = Join-Words ([regex]::Match($f, '\A\s*["'']?([^"'',]+)').Groups[1].Value)
            $ok = $false
            foreach ($g in $r.headlines, $r.text) { if ($g -match ('\A\s*["'']?' + [regex]::Escape($first) + '["'']?\s*(?:,|\z)')) { $ok = $true } }
            if (-not $ok) { & $bad "the typeface $first is not one of the bakery's" }
        }
    }
    if ($t -match '<small\b' -or $css -match 'font-size\s*:\s*(?:x+-)?small') { & $bad "letters smaller than $($r.small)" }
    if ($t -match '<script\b|\son[a-z]+\s*=') { & $bad 'a small program inside the page' }
    if ($t -match '(?:src|href)\s*=\s*["'']?(?:https?:)?//|url\(\s*["'']?(?:https?:)?//|@import') { & $bad 'something fetched from the internet' }
    , $w.ToArray()
}

# ---- the page: the frame, with the pieces that passed in their places ----
function Get-Pieces { if ([IO.Directory]::Exists($pieces)) { [IO.Directory]::GetFiles($pieces, '*.html') | Sort-Object } }
function Get-Page {
    $r = Get-Rules
    $vars = ''
    foreach ($c in $r.order) { $vars += "  --$($c[0]): $($c[1]);`n" }
    $vars += "  --headlines: $($r.headlines);`n  --text: $($r.text);`n"
    $t = (Read-Text (Join-Path $own 'frame.html')).Replace('/* rules */', $vars)
    $rest = ''
    foreach ($f in Get-Pieces) {
        $name = [IO.Path]::GetFileNameWithoutExtension($f)
        if ($name -cmatch '-[AB]\z') { continue }
        $slot = "<!-- piece: $name -->"
        if ($t.Contains($slot)) { $t = $t.Replace($slot, (Read-Text $f)) } else { $rest += (Read-Text $f) + "`n" }
    }
    [regex]::Replace($t.Replace('<!-- new pieces -->', $rest), '<!-- piece: [a-z]+ -->', '')
}
# a piece by itself, for the board
function Get-Alone([string]$piece) {
    $p = Get-Page
    $a = $p.IndexOf('<body>'); $b = $p.LastIndexOf('</body>')
    $p.Substring(0, $a) + "<body>`n<main style=`"padding-top:1.5rem`">`n" + $piece + "`n</main>`n" + $p.Substring($b)
}
function Get-Last {
    $n = 0
    if ([IO.Directory]::Exists($kept)) { foreach ($d in [IO.Directory]::GetDirectories($kept)) { $k = [int][IO.Path]::GetFileName($d); if ($k -gt $n) { $n = $k } } }
    $n
}
# write the page and keep this state of it
function Save-Page([string]$what) {
    Write-Text (Join-Path $site 'index.html') (Get-Page)
    $n = (Get-Last) + 1
    $to = Join-Path $kept "$n"
    [void][IO.Directory]::CreateDirectory($to)
    foreach ($f in Get-Pieces) { [IO.File]::Copy($f, (Join-Path $to ([IO.Path]::GetFileName($f))), $true) }
    [IO.File]::Copy($rulesFile, (Join-Path $to 'Design rules.txt'), $true)
    Add-Note 'page' @('n', $n, 'what', $what)
}
function Get-Place([string]$f) {
    $f = $f.Replace('\', '/')
    $here = $root.Replace('\', '/').TrimEnd('/') + '/'
    if ($f.StartsWith($here, [StringComparison]::OrdinalIgnoreCase)) { $f = $f.Substring($here.Length) }
    $f -replace '\A\./', ''
}

# ---- the moments ----
$event = $null
if (@('said', 'guard', 'handed', 'end') -contains $step) {
    try {
        $in = New-Object IO.StreamReader ([Console]::OpenStandardInput()), $plain
        $event = $in.ReadToEnd() | ConvertFrom-Json
    } catch { Stop-Step 'The step could not be read.' }
    if ($null -eq $event) { Stop-Step 'The step could not be read.' }
}

switch ($step) {
    'said' {
        $words = [string]$event.prompt
        # Claude's own notices are not the person's words
        if ($words -match '\A\s*(?:<|/)' -or $words -notmatch '\S') { exit 0 }
        Add-Note 'said' @('words', $words)
    }
    'guard' {
        try {
            $what = $event.tool_input
            if ($null -eq $what) { Stop-Step 'The step could not be read.' }
            $helper = $null -ne $event.agent_id
            if (@('Agent', 'Task') -ccontains $event.tool_name) {
                if ($helper) { Stop-Step 'A helper has no helpers.' }
                if ($what.subagent_type -cne 'helper') { Stop-Step 'Use the helper named "helper".' }
                $p = ([string]$what.prompt).Replace("`r", '')
                $piece = [regex]::Match($p, '(?m)^Piece:[ \t]*([a-z]+)[ \t]*$')
                $wish = [regex]::Match($p, '(?m)^Wish:[ \t]*(\S.*?)[ \t]*$')
                $pair = [regex]::IsMatch($p, '(?m)^Versions:[ \t]*two[ \t]*$')
                if (-not ($piece.Success -and $wish.Success)) { Stop-Step 'The brief needs a line "Piece: <one small word>" and a line "Wish: <the person''s own words>".' }
                $w = Join-Words ($wish.Groups[1].Value -replace '\A"(.*)"\z', '$1')
                $all = Join-Words ((@(Get-Record) | Where-Object { $_.kind -ceq 'said' } | ForEach-Object { $_.words }) -join "`n")
                if ($all.IndexOf($w, [StringComparison]::Ordinal) -lt 0) {
                    Stop-Step "The wish is not in the person's own words. Copy it letter for letter from their message, with nothing added."
                }
                $many = 'one'; if ($pair) { $many = 'two' }
                Add-Note 'wish' @('piece', $piece.Groups[1].Value, 'words', $w, 'versions', $many)
                exit 0
            }
            if ($null -ne $what.command) {
                if ($helper) { Stop-Step 'A helper runs no commands. Hand in the piece as a file.' }
                if ([string]$what.command -cmatch ('\A\s*' + [regex]::Escape($run) + ' (?:start|record|pick [a-z]+ [AB]|back [0-9]+)\s*\z')) {
                    '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"a step of foremain"}}'
                    exit 0
                }
                Stop-Step "The only commands here are: $run start, record, pick <piece> <A or B>, back <number>. Run one alone."
            }
            $file = $what.file_path; if ($null -eq $file) { $file = $what.notebook_path }
            if ($null -eq $file) { Stop-Step 'The step names no file.' }
            $file = Get-Place $file
            if ($helper) {
                if ($file -cmatch '\APieces/[a-z]+(?:-[AB])?\.html\z') { exit 0 }
                Stop-Step 'A helper hands in one file: Pieces/<piece>.html, or Pieces/<piece>-A.html and Pieces/<piece>-B.html.'
            }
            if ($file -ceq 'Design rules.txt') { exit 0 }
            Stop-Step 'The foreman makes no pieces. Give the wish to a helper. Only "Design rules.txt" can be changed here, when the person asks for it.'
        } catch { Stop-Step 'The step could not be checked.' }
    }
    'handed' {
        $file = Get-Place ([string]$event.tool_input.file_path)
        if ($file -ceq 'Design rules.txt') {
            $turn = Wait-Turn
            try { Add-Note 'rules' @('changes', @(Get-Changes)); Save-Page 'new design rules' } finally { $turn.Close() }
            exit 0
        }
        if ($file -cnotmatch '\APieces/(([a-z]+)(?:-([AB]))?)\.html\z') { exit 0 }
        $name = $Matches[1]; $piece = $Matches[2]; $side = $Matches[3]
        $turn = Wait-Turn
        try {
            $t = Read-Text (Join-Path $root $file)
            $w = Get-Wrong $t
            $n = 1 + @(Get-Record | Where-Object { $_.kind -ceq 'handed' -and $_.name -ceq $name }).Count
            Write-Text (Join-Path $site "seen-$name-$n.html") (Get-Alone $t)
            Add-Note 'handed' @('name', $name, 'piece', $piece, 'n', $n, 'wrong', $w)
            if ($w.Count) {
                [Console]::Error.WriteLine('foremain sent the piece back. It is not on the page and the person has not been asked about it. ' +
                    'Against the design rules: ' + ($w -join '; ') + ". The rules:`n" + (Read-Text $rulesFile) + "`nMend $file and hand it in again.")
                exit 2
            }
            [void][IO.Directory]::CreateDirectory($pieces)
            Write-Text (Join-Path $pieces "$name.html") $t
            if ($side) {
                $other = 'A'; if ($side -ceq 'A') { $other = 'B' }
                if ([IO.File]::Exists((Join-Path $pieces "$piece-$other.html"))) { Add-Note 'choose' @('piece', $piece) }
            } else { Save-Page $piece }
        } finally { $turn.Close() }
    }
    'end' {
        $told = [regex]::Match((Read-Text ([string]$event.agent_transcript_path)), 'Piece:\s*([a-z]+)')
        if ($told.Success) { Add-Note 'end' @('piece', $told.Groups[1].Value, 'says', (Join-Words ([string]$event.last_assistant_message))) }
    }
    'start' {
        Add-Note 'start'
        if ((Get-Last) -eq 0) { Save-Page 'as it was' }
        $board = Join-Path $root 'Board.html'
        try {
            if ($env:FOREMAIN_OPEN) { & $env:FOREMAIN_OPEN $board } else { Start-Process -FilePath $board }
            'The board is open in the browser. It follows everything by itself.'
        } catch { 'The board is the file Board.html in this folder. Ask them to open it with a double click.' }
    }
    'pick' {
        $from = Join-Path $pieces "$one-$two.html"
        if (-not [IO.File]::Exists($from)) { "There is no version $two of $one."; exit 1 }
        $turn = Wait-Turn
        try {
            Write-Text (Join-Path $pieces "$one.html") (Read-Text $from)
            Add-Note 'pick' @('piece', $one, 'side', $two)
            Save-Page $one
        } finally { $turn.Close() }
        "Version $two is on the page. The other one is kept."
    }
    'back' {
        $from = Join-Path $kept $one
        if ($one -notmatch '\A[0-9]+\z' -or -not [IO.Directory]::Exists($from)) { "There is no page number $one."; exit 1 }
        $turn = Wait-Turn
        try {
            # pieces that came later leave the page; every one of them stays in the versions
            $aside = Join-Path $own ('aside/' + [guid]::NewGuid().ToString('N'))
            [void][IO.Directory]::CreateDirectory($aside)
            foreach ($f in @(Get-Pieces)) { [IO.File]::Move($f, (Join-Path $aside ([IO.Path]::GetFileName($f)))) }
            foreach ($f in [IO.Directory]::GetFiles($from, '*.html')) { [IO.File]::Copy($f, (Join-Path $pieces ([IO.Path]::GetFileName($f))), $true) }
            Write-Text $rulesFile (Read-Text (Join-Path $from 'Design rules.txt'))
            Add-Note 'back' @('n', $one)
            Save-Page "page $one again"
        } finally { $turn.Close() }
        "Page $one is back. The page from before is kept too."
    }
    'record' {
        foreach ($e in Get-Record) {
            $o = $e.kind
            foreach ($p in ($e.PSObject.Properties | Where-Object { @('t', 'kind') -cnotcontains $_.Name } | Sort-Object Name)) {
                $v = $p.Value -join '; '; if ($v -eq '') { $v = 'nothing' }
                $o += " | $($p.Name): $v"
            }
            $o
        }
    }
    default { 'Unknown step.'; exit 1 }
}
