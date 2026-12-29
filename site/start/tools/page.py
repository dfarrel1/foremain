# page.py OLD NEW WALK: builds the start page; the steps for getting Claude and the folder come from the page before
import json, re, sys
old = open(sys.argv[1]).read()
body = open('page-body.html').read()
steps = re.search(r'<ol class="steps".*?>(.*?)\n    </ol>', old, re.S)[1]
items = re.split(r'\n      (?=<li[ >])', steps)
items = [i for i in items if '<h3>' in i]
def inner(i): return re.sub(r'\s*</div>\s*(</li>)?\s*$', '', re.search(r'</h3>(.*)', i, re.S)[1])
get = inner(items[0]); folder = inner(items[1]); opened = re.search(r'</h3>(.*)', items[2], re.S)[1]
get = get.replace('Do step 2 first.', 'Do step 1 below first.').replace('Then skip step 3:', 'Then skip step 2:')
opened = opened.replace("The folder holds the bakery's page and foremAIn, nothing else.", "The folder holds the bakery's page, the board and foremAIn, nothing else.")
folder = folder.replace('starter folder', 'bakery folder')
rec = [json.loads(l.strip()[9:-2]) for l in open(sys.argv[3]) if l.startswith('foremain(')]
rec = [e for e in rec if e['kind'] in ('wish', 'handed', 'choose')]
for e in rec: e.pop('t'); 
body = body.replace('@@GET@@', get).replace('@@FOLDER@@', folder).replace('@@OPEN@@', opened)
body = body.replace('@@RECORD@@', ',\n  '.join(json.dumps(e, ensure_ascii=False).replace('<', '\\u003c') for e in rec))
top = old[:old.index('<style')]
top = re.sub(r'<title>.*?</title>', '<title>foremAIn: a foreman for the work you give to AI</title>', top)
d = 'Ask for several things at once. foremAIn keeps each wish in your words, gives it to a helper, sends back what breaks your design rules, and asks you when there is something to choose.'
top = re.sub(r'(<meta (?:name|property)="(?:og:|twitter:)?description" content=")[^"]*', lambda m: m[1] + d, top)
top = re.sub(r'(<meta (?:name|property)="(?:og|twitter):title" content=")[^"]*', lambda m: m[1] + 'A foreman for the work you give to AI', top)
style = re.search(r'<style>(.*?)</style>', old, re.S)[1]
style = re.sub(r'^\.(try|hint|say|uses)[^\n]*\n', '', style, flags=re.M).replace('  .uses { grid-template-columns: minmax(0, 1fr); }\n', '')
style = re.sub(r'^/\*.*?\*/\n', '/* this page only: the first screen with a real run to play, who does what, the example, and the numbered steps */\n', style.lstrip('\n'), count=1)
open(sys.argv[2], 'w').write(top + '<link rel="stylesheet" href="board.css">\n<style>\n' + style + open('page-style.css').read() + '</style>\n</head>\n' + body)
print(len(items), [re.sub('<[^>]+>', '', re.search('<h3>.*?</h3>', i)[0]) for i in items])
