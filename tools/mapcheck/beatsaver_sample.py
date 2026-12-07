#!/usr/bin/env python3
# Downloads a sample of BeatSaver maps of all format versions (old v2 maps, v3, current v4) for
# tools/mapcheck. Used by CI only; the maps are not committed.
#
# Usage: beatsaver_sample.py <output dir> [maps per query]

import json
import os
import sys
import urllib.request

API = "https://api.beatsaver.com"

QUERIES = [
    "/maps/latest?sort=FIRST_PUBLISHED&before=2019-06-01T00:00:00Z&pageSize={n}", # v2.0
    "/maps/latest?sort=FIRST_PUBLISHED&before=2021-06-01T00:00:00Z&pageSize={n}", # v2.x
    "/maps/latest?sort=FIRST_PUBLISHED&before=2022-09-01T00:00:00Z&pageSize={n}", # v2.6, early v3
    "/maps/latest?sort=FIRST_PUBLISHED&before=2023-09-01T00:00:00Z&pageSize={n}", # v3.x
    "/maps/latest?sort=FIRST_PUBLISHED&before=2025-01-01T00:00:00Z&pageSize={n}", # v3/v4
    "/maps/latest?sort=FIRST_PUBLISHED&pageSize={n}", # Current
    "/search/text/0?sortOrder=Curated&curated=true&pageSize={n}", # Curated
    "/search/text/0?sortOrder=Rating&pageSize={n}", # Popular
]

def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "rsaber-mapcheck (CI)"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()

def main():
    out = sys.argv[1]
    n = int(sys.argv[2]) if len(sys.argv) > 2 else 10
    os.makedirs(out, exist_ok=True)

    seen = set()
    for query in QUERIES:
        try:
            docs = json.loads(get(API + query.format(n=n))).get("docs", [])
        except Exception as e:
            print(f"query failed: {query}: {e}")
            continue

        for doc in docs[:n]:
            key = doc.get("id")
            versions = doc.get("versions") or []
            if not key or key in seen or not versions:
                continue
            seen.add(key)

            path = os.path.join(out, f"{key}.zip")
            try:
                with open(path, "wb") as f:
                    f.write(get(versions[0]["downloadURL"]))
                print(f"{key} {doc.get('uploaded', '')[:10]} {doc.get('name', '')}")
            except Exception as e:
                print(f"download failed: {key}: {e}")

if __name__ == "__main__":
    main()
