# pack.py KIT OUT: the Windows folder's settings and instructions from the Mac ones, and both downloads
import json, re, shutil, sys, zipfile
from pathlib import Path
start = Path(sys.argv[1])
mac, win = start / 'starter', start / 'starter-windows'
run = 'powershell -NoProfile -ExecutionPolicy Bypass -File .claude/foremain/foremain.ps1'
(win / '.claude/CLAUDE.md').write_text((mac / '.claude/CLAUDE.md').read_text().replace('perl .claude/foremain/foremain.pl', run))
s = json.loads((mac / '.claude/settings.json').read_text())
s['permissions']['allow'] = [a for a in s['permissions']['allow'] if 'Bash' not in a] + [f'Bash({run}:*)', f'PowerShell({run} *)']
s['permissions']['deny'].insert(1, 'PowerShell(Remove-Item *)')
for groups in s['hooks'].values():
    for g in groups:
        for h in g['hooks']:
            step = re.search(r'foremain\.pl" (\w+)', h['command'])[1]
            h.update(command='powershell.exe', timeout=30, args=['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', '${CLAUDE_PROJECT_DIR}/.claude/foremain/foremain.ps1', step])
            if step == 'guard': h['onFailure'] = 'block'
(win / '.claude/settings.json').write_text(json.dumps(s, indent=2) + '\n')
for f in ('board.js', 'board.css'): shutil.copy(mac / '.claude/foremain' / f, start / f)    # the start page plays a recording on the same board
def pack(out, windows):
    files = {p.relative_to(mac).as_posix(): p for p in sorted(mac.rglob('*')) if p.is_file()}
    if windows:
        files.pop('.claude/foremain/foremain.pl')
        files.update({p.relative_to(win).as_posix(): p for p in sorted(win.rglob('*')) if p.is_file()})
    with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED) as z:
        for name, p in sorted(files.items()):
            b = p.read_bytes()
            if windows and p.suffix in ('.ps1', '.txt'): b = b.replace(b'\n', b'\r\n')
            i = zipfile.ZipInfo(name if windows else 'Oak Street Bakery/' + name, (2026, 12, 28, 12, 0, 0))
            i.compress_type = zipfile.ZIP_DEFLATED; i.external_attr = 0o100644 << 16
            z.writestr(i, b)
pack(start / 'bakery-mac-linux.zip', False)
pack(start / 'bakery-windows.zip', True)
