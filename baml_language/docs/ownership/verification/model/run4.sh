#!/bin/bash
# run4.sh seconds [rule off] : four fuzzers side by side; fails if one crashed or found something
D=$(mktemp -d); base=${BASE:-$RANDOM}
for s in 1 2 3 4; do python3 fuzz.py $((base+s)) "$@" > $D/$s 2>&1 & done; wait
python3 - $D <<'PY'
import json,sys
wrong=0
for s in '1234':
    t=open(f'{sys.argv[1]}/{s}').read()
    try: d=json.loads(t)
    except Exception: print('CRASH', t[-700:]); wrong+=1; continue
    wrong+=d['found'] is not None
    print('==', {k:v for k,v in d.items() if k!='src'}); print(d.get('src',''))
sys.exit(wrong>0)
PY
