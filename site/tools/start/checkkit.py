# checkkit.py FOLDER pl|ps: plays Claude's events into the kit and holds what comes out against what must come out
import json, os, re, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
F, kind = os.path.abspath(sys.argv[1]), sys.argv[2]
cmd = ['perl', '.claude/foremain/foremain.pl'] if kind == 'pl' else ['powershell', '-NoProfile', '-File', '.claude/foremain/foremain.ps1']
run = 'perl .claude/foremain/foremain.pl' if kind == 'pl' else 'powershell -NoProfile -ExecutionPolicy Bypass -File .claude/foremain/foremain.ps1'
env = dict(os.environ, CLAUDE_PROJECT_DIR=F, FOREMAIN_OPEN=os.environ.get('FOREMAIN_OPEN', '/bin/true'))
bad = n = 0
def go(step, ev=None, *a):
    r = subprocess.run(cmd + [step, *a], cwd=F, env=env, input=json.dumps(ev) if ev is not None else '', text=True, capture_output=True)
    return r.returncode, r.stdout + r.stderr
def ok(what, x, got=''):
    global bad, n; n += 1
    if not x: bad += 1; print('WRONG', what, str(got)[:300])
def wish(p, w, more=''): return go('guard', dict(tool_name='Agent', tool_input=dict(subagent_type='helper', description='x', prompt=f'Piece: {p}\nWish: {w}\n{more}')))
def hand(name, text):
    p = f'{F}/Pieces/{name}.html'; os.makedirs(F + '/Pieces', exist_ok=True); open(p, 'w').write(text)
    return go('handed', dict(tool_name='Write', agent_id='a', tool_input=dict(file_path=p)))
page = lambda: open(F + '/Website/index.html').read()
r = go('start'); ok('start', r[0] == 0, r); ok('first page', 'baked every morning' in page() and '--crust: #9a3f14' in page(), page()[:500])
said = 'Show our "hours" big.\nPut the caf\u00e9\u2019s <b>prices</b> on, 100% \\ as it is \U0001F950. Two tops, $5 & more'
ok('said', go('said', dict(prompt=said))[0] == 0)
ok('notice left out', go('said', dict(prompt='<task-notification>x'))[0] == 0)
ok('own words', wish('hours', 'Show our "hours" big.')[0] == 0)
r = wish('prices', 'Put the caf\u00e9\u2019s <b>prices</b> on, 100% \\ as it is \U0001F950.'); ok('own words, odd letters', r[0] == 0, r)
r = wish('top', 'Two tops, $5 & more', 'Versions: two\n'); ok('two', r[0] == 0, r)
r = wish('x', 'Make it modern'); ok('invented wish refused', r[0] == 2 and 'letter for letter' in r[1], r)
ok('other helper refused', go('guard', dict(tool_name='Agent', tool_input=dict(subagent_type='Explore', prompt='x')))[0] == 2)
g = lambda **k: go('guard', k)[0]
ok('foreman makes no piece', g(tool_name='Write', tool_input=dict(file_path=F + '/Pieces/hours.html')) == 2)
ok('helper hands in', g(tool_name='Write', agent_id='a', tool_input=dict(file_path=F + '/Pieces/hours.html')) == 0)
for f in ('/Website/index.html', '/.claude/settings.json', '/Pieces/../Board.html', '/Design rules.txt'): ok('helper not ' + f, g(tool_name='Write', agent_id='a', tool_input=dict(file_path=F + f)) == 2)
ok('rules by foreman', g(tool_name='Edit', tool_input=dict(file_path=F + '/Design rules.txt')) == 0)
for c, want in ((f'{run} start', 0), (f'{run} pick top A', 0), (f'{run} back 2', 0), (f'{run} start; rm -rf x', 2), ('rm -rf .', 2), (f'{run} start\nrm x', 2), ('ls', 2)):
    ok('command ' + c, g(tool_name='Bash', tool_input=dict(command=c)) == want)
ok('empty refused', subprocess.run(cmd + ['guard'], cwd=F, env=env, input='not json', text=True, capture_output=True).returncode == 2)
print_list = open(F + '/From the printer/Price list.html').read()
r = hand('prices', print_list); ok('printed list back', r[0] == 2 and '#0072ce' in r[1] and 'letters of 11, and the smallest allowed is 16' in r[1] and 'typeface Arial' in r[1], r)
ok('not on the page', 'Country loaf' not in page())
good = lambda w, css='': f'<section class="p"><style>.p {{ color: var(--ink); background: #F3DCAA; font: bold 1.2rem/1.4 var(--headlines); {css} }}</style><h2>{w}</h2></section>'
with ThreadPoolExecutor(4) as x: rs = list(x.map(lambda a: hand(*a), [('hours', good('HOURS $1 $& \\1')), ('prices', good('PRICES')), ('top-A', good('TOPA')), ('top-B', good('TOPB'))]))
ok('four at once', all(r[0] == 0 for r in rs), rs)
ok('both on the page', 'HOURS $1 $& \\1' in page() and 'PRICES' in page() and 'TOPA' not in page() and page().index('HOURS') < page().index('PRICES'))
for css, word in (('color: red', 'color red'), ('color: #fff', '#ffffff'), ('background: rgba(0,0,0,.5)', 'rgba'), ('font-size: .8rem', 'letters of 13'), ('font-size: 9pt', 'letters of 12'), ('font-family: "Comic Sans MS", x', 'Comic Sans MS'), ('font: 11px Arial', 'Arial'), ('font-size: small', 'smaller than'), ('background: url(https://x.y/z)', 'internet')):
    r = hand('about', good('X', css)); ok(css, r[0] == 2 and word in r[1], r)
for css in ('font-family: Georgia, serif', 'white-space: nowrap', 'border: 2px solid var(--leaf)', 'font-size: 1rem', 'font: inherit'):
    r = hand('about', good('X', css)); ok('fine: ' + css, r[0] == 0, r)
ok('pick', go('pick', None, 'top', 'B')[0] == 0 and 'TOPB' in page() and 'TOPA' not in page())
r = open(F + '/Design rules.txt').read(); open(F + '/Design rules.txt', 'w', newline='').write(r.replace('#3d5638', '#4c8a44'))
ok('rules change', go('handed', dict(tool_name='Edit', tool_input=dict(file_path=F + '/Design rules.txt')))[0] == 0 and '--leaf: #4c8a44' in page())
ok('rules change is told', any(e['kind'] == 'rules' and e.get('changes') == ['leaf #3d5638 #4c8a44'] for e in [json.loads(l[9:-2]) for l in open(F + '/.claude/foremain/record.js', encoding='utf-8').read().split('\n') if l]))
ok('back', go('back', None, '1')[0] == 0 and 'HOURS' not in page() and '--leaf: #3d5638' in page() and 'baked every morning' in page())
ok('back unknown', go('back', None, '99')[0] == 1)
open(F + '/t.jsonl', 'w').write(json.dumps(dict(message='Piece: hours\nWish: x')))
ok('end', go('end', dict(agent_transcript_path=F + '/t.jsonl', last_assistant_message='The list \u201cx\u201d is missing.'))[0] == 0)
ev = [json.loads(l[9:-2]) for l in open(F + '/.claude/foremain/record.js', encoding='utf-8').read().split('\n') if l]
ok('kept word for word', [e['words'] for e in ev if e['kind'] == 'said'] == [said], ev[:4])
ok('wishes', [e['piece'] for e in ev if e['kind'] == 'wish'] == ['hours', 'prices', 'top'])
ok('one finding is a list', all(isinstance(e['wrong'], list) for e in ev if e['kind'] == 'handed'))
ok('says', ev[-1]['says'] == 'The list \u201cx\u201d is missing.', ev[-1])
r = go('record'); ok('record', r[0] == 0 and 'said | words: ' in r[1] and 'pick | piece: top | side: B' in r[1], r)
print(f'{kind}: {n} checks, {bad} wrong'); sys.exit(bad > 0)
