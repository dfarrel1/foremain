# guard.ps1: asked before every step Claude takes in this folder on Windows. It names what may happen; all else is
# refused. guard.pl does the same on a Mac and on Linux.
#
#   Commands: the steps of foremain.ps1, one at a time. No other command, so none that deletes or moves.
#   Changes:  files inside Website. Not the saved versions, the board, or foremain's own files.
#
# Exit 2 refuses a step and tells Claude why. One of the keeper's own steps is let through without a question.
# A change to a file goes on to Claude's own permission rules. Plain ASCII only, for PowerShell 5.1.
$ErrorActionPreference = 'Stop'

function Stop-Step([string]$why) {
    [Console]::Error.WriteLine("foremain refused this step. Nothing was changed. $why")
    exit 2
}

try {
    $in = New-Object IO.StreamReader ([Console]::OpenStandardInput()), (New-Object Text.UTF8Encoding $false)
    $what = ($in.ReadToEnd() | ConvertFrom-Json).tool_input
    if ($null -eq $what) { Stop-Step 'The step could not be read.' }

    if ($null -ne $what.command) {
        # the round double quotes and single quotes of typography close a text in PowerShell, so names may not hold them
        $keeper = 'powershell -NoProfile -ExecutionPolicy Bypass -File \.claude/foremain/foremain\.ps1'
        $name = '"[^"`$\\\r\n\u201c-\u201e\u2018-\u201b]*"|''[^''"\\\r\n\u2018-\u201e]*''|[A-Za-z0-9_][A-Za-z0-9_-]*'
        if ([string]$what.command -cmatch "\A\s*$keeper (?:start|list|send|save (?:$name)|back [0-9]+)\s*\z") {
            '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"a step of foremain"}}'
            exit 0
        }
        Stop-Step ('The only commands here are: powershell -NoProfile -ExecutionPolicy Bypass -File .claude/foremain/foremain.ps1 ' +
            'start, save "<name>", list, back <number>, send. Run one alone. Read and change the files in Website with your file tools.')
    }

    $file = $what.file_path
    if ($null -eq $file) { $file = $what.notebook_path }
    if ($null -eq $file) { Stop-Step 'The step names no file.' }
    $file = ([string]$file) -replace '\\', '/'
    $here = (([string]$env:CLAUDE_PROJECT_DIR) -replace '\\', '/').TrimEnd('/')
    # Git Bash writes C:/ as /c/
    $here = $here -replace '^/([A-Za-z])/', '$1:/'
    $file = $file -replace '^/([A-Za-z])/', '$1:/'
    if ($here -and $file.StartsWith("$here/", [StringComparison]::OrdinalIgnoreCase)) { $file = $file.Substring($here.Length + 1) }
    $file = $file -replace '\A\./', ''
    # no way out of the folder: no part that ends in a dot or a space (Windows drops those), no second name after a colon
    if ($file -match '\AWebsite/[^/]' -and $file -notmatch '[. ](/|\z)|:|//|[\x00-\x1f]') { exit 0 }
    Stop-Step 'Only files inside Website may be changed.'
} catch {
    Stop-Step 'The step could not be read.'
}
