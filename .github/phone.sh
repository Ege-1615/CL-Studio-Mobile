set +e
sudo apt-get install -y -qq webp tesseract-ocr imagemagick >/dev/null 2>&1
curl -sLo wl.apk https://github.com/MysticMoonless/WL-Studio-Mobile/releases/download/v0.6.13/WL-Studio-0.6.13-Android.apk; ls -l wl.apk
sudo modprobe binder_linux devices=binder,hwbinder,vndbinder
for i in 1 2 3; do sudo docker rm -f android >/dev/null 2>&1; sudo docker run -itd --privileged --name android redroid/redroid:13.0.0-latest androidboot.redroid_width=1280 androidboot.redroid_height=720 androidboot.redroid_dpi=240 androidboot.redroid_gpu_mode=guest | tail -1; sleep 45; sudo docker ps | grep -q android && break; done
A() { sudo docker exec android sh -c "$1"; }
P=dev.daijro.honeydew.debug
shot() { A 'screencap -p /data/local/tmp/s.png'; sudo docker cp android:/data/local/tmp/s.png s.png >/dev/null 2>&1; cwebp -quiet -q 45 -resize 960 0 s.png -o s.webp; echo "SHOT $1 $(base64 -w0 s.webp)"; }
tap() { A "input tap $1 $2"; sleep ${3:-2}; }
cat > find.py <<'X'
import sys,subprocess
want=sys.argv[1].lower().split(); nth=int(sys.argv[2]) if len(sys.argv)>2 else 0
hits=[]
for inv in ([],['-negate']):
    subprocess.run(['convert','s.png','-resize','200%','-colorspace','Gray',*inv,'o.png'])
    t=subprocess.run(['tesseract','o.png','-','--psm','11','tsv'],capture_output=True,text=True).stdout.splitlines()[1:]
    w=[l.split('\t') for l in t]; w=[(x[11].lower().strip(),int(x[6]),int(x[7]),int(x[8]),int(x[9])) for x in w if len(x)>11 and x[11].strip()]
    for i in range(len(w)):
        if all(i+k<len(w) and v in w[i+k][0] for k,v in enumerate(want)):
            a=w[i]; b=w[i+len(want)-1]; hits.append(((a[1]+b[1]+b[3])//4,(a[2]+a[4]//2)//2))
hits=sorted({(x//12*12,y//12*12):(x,y) for x,y in hits}.values(),key=lambda h:(h[1],h[0]))
print(*(hits[nth] if len(hits)>abs(nth)-(nth<0) else ()))
X
taptext() { A 'screencap -p /data/local/tmp/s.png'; sudo docker cp android:/data/local/tmp/s.png s.png >/dev/null 2>&1; at=$(python3 find.py "$1" ${3:-0}); echo "[$1] at $at"; [ -n "$at" ] && tap $at ${2:-2}; [ -n "$at" ]; }
sudo docker cp $(ls *.apk | head -1) android:/data/local/tmp/a.apk; A 'pm install -g /data/local/tmp/a.apk'
A "appops set $P MANAGE_EXTERNAL_STORAGE allow; mkdir -p /sdcard/Download/Plugins"
curl -sLo s.zip https://github.com/surge-synthesizer/releases-xt/releases/download/1.3.4/surge-xt-win64-1.3.4-pluginsonly.zip; mkdir s; unzip -qo s.zip -d s
curl -sLo d.zip https://github.com/michaelwillis/dragonfly-reverb/releases/download/3.2.10/dragonfly-reverb-3.2.10-win64.zip; mkdir d; unzip -qo d.zip -d d; cp d/*/DragonflyHallReverb-vst.dll s/
sudo docker cp s android:/data/media/0/Download/Plugins/; A 'chown -R media_rw:media_rw /data/media/0/Download/Plugins; ls -la /sdcard/Download/Plugins/s'
A "ls -la /data/app/*/$P*/lib/arm64"
start() { A "am start -n $P/dev.daijro.honeydew.HoneydewActivity >/dev/null"; sleep ${1:-12}; }
start 20; shot first
A 'input keyevent 3'; sleep 4; A "am force-stop $P"; sleep 1
A "find /data/data/$P -name storage.json; ls /data/data/$P /data/data/$P/files"
S=$(A "find /data/data/$P -name 'storage.json' | head -1" | tr -d '\r')
sudo docker cp "android:$S" st.json; sudo chmod 666 st.json
python3 - <<'X'
import json
d=json.load(open('st.json')); k='honeydew.settings'; s=json.loads(d.get(k,'{}'))
s.update(language=0,soundsNoticeSeen='9999',whatsNewSeen='9999',checkForUpdates=False,pluginFolders=['/storage/emulated/0/Download/Plugins'])
d[k]=json.dumps(s); json.dump(d,open('st.json','w')); print(list(d))
X
O=$(A "stat -c %u:%g $S" | tr -d '\r'); sudo docker cp st.json "android:$S"; A "chown $O $S"
A 'settings put secure immersive_mode_confirmations confirmed'; A 'logcat -c'; start 15; shot second
. .github/taps.sh
echo; A "logcat -d | grep -i 'honeydew\|wine\|avc\|F DEBUG\|seccomp' | tail -40"
