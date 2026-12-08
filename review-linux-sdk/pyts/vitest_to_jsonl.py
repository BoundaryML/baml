"""vitest --reporter=json output -> the results.jsonl classify.py reads. A failure
whose message names NativeUnavailableError (or says "is not available on the
native back end") counts as not available; a file that fails to load is a
collection error."""
import json, re, sys
d = json.load(open(sys.argv[1]))
for f in d.get("testResults", []):
    name = f.get("name", "").split("/node/")[-1]
    if not f.get("assertionResults") and f.get("status") == "failed":
        print(json.dumps({"test": name, "status": "collection_error", "why": (f.get("message") or "")[-400:]}))
        continue
    for a in f["assertionResults"]:
        t = name + " > " + a.get("fullName", a.get("title", ""))
        st = a["status"]
        msg = "\n".join(a.get("failureMessages") or [])
        if st == "failed":
            m = re.search(r"NativeUnavailableError: ([^\n]*)|([^\n]*is not available on the native back end[^\n]*)", msg)
            if m:
                print(json.dumps({"test": t, "status": "unavailable", "why": (m.group(1) or m.group(2)).strip()}))
                continue
            print(json.dumps({"test": t, "status": "failed", "why": msg[:600]}))
        elif st == "passed":
            print(json.dumps({"test": t, "status": "passed", "why": ""}))
        else:
            print(json.dumps({"test": t, "status": "skipped", "why": st}))
