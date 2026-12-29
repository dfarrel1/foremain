command -v python3 >/dev/null || { apt-get -qq update >/dev/null 2>&1; apt-get -qq install -y python3 >/dev/null 2>&1; }
ln -s $(command -v pwsh) /usr/bin/powershell
cp -R /w /k; [ -d /win ] && cp -R /win/. /k/; cd /k; python3 /c.py /k ps
