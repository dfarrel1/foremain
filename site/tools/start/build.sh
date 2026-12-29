#!/bin/bash
# build.sh N: kit, downloads and page from the sources into the branch (the pictures stay)
cd "${ROOM:?the working folder}"; mkdir -p old/b$1; mv repo/site/start/starter repo/site/start/starter-windows old/b$1/
cp -R kit repo/site/start/starter; cp -R win repo/site/start/starter-windows
python3 -I pack.py repo/site/start && python3 -I page.py page-before.html repo/site/start/index.html run.js
