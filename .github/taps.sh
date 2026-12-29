down() { A "for i in $(seq -s' ' ${1:-6}); do input swipe 900 620 900 200 250; done"; sleep 2; }
row() { A 'screencap -p /data/local/tmp/s.png'; sudo docker cp android:/data/local/tmp/s.png s.png >/dev/null 2>&1; at=$(python3 find.py "$1" 0); echo "[$1] at $at"; [ -n "$at" ] && tap 1079 ${at#* } ${2:-2}; }
tap 1225 35 3; tap 980 96 2; down 14; A 'input swipe 900 250 900 600 400'; sleep 2;  A 'input swipe 900 250 900 600 400'; sleep 2; A 'input swipe 900 250 900 330 900'; sleep 2
row "to run windows"; shot ask; tap 540 490 3; shot going
for i in 1 2 3 4 5 6 7 8; do sleep 8; F=$(A "find /data/data/$P -name runtime.txt" | tr -d '\r'); [ -n "$F" ] && break; done; echo "installed after $i: $F"; sleep 3; W=$(dirname "$F")
A "input keyevent 4"; sleep 25; A "ps -A -o PID,RSS,ARGS | grep -i 'wl-br\|wine\|honeyd' | cut -c1-150; cat $W/log.txt | tail -5"
tap 1240 35 2; tap 640 332 2; taptext "Surge XT (VST3" 12; tap 1225 262 3
tap 900 145 3; shot all; tap 700 60 2; A 'input text cutoff'; sleep 3; shot find; A 'input keyevent 4'; sleep 1;  A 'input keyevent 4'; sleep 2; shot back
A 'input keyevent 3'; sleep 5; A "am force-stop $P"; sleep 2; A "ps -A -o PID,ARGS | grep -ic 'wl-br\|wineserver'"
start 25; shot again; tap 1225 262 3; shot again2; A "ps -A -o PID,RSS,ARGS | grep -i 'wl-br\|wine\|honeyd' | cut -c1-150"
