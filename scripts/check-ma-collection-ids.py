#!/usr/bin/env python3
"""Vérifie sans clé que les sagas, studios et listes Trakt de Ma-Collection existent encore."""
import collections
import concurrent.futures
import datetime
import gzip
import json
import sys
import time
import urllib.error
import urllib.request

EXPORT = ("https://raw.githubusercontent.com/anderson76389/Ma-Collection/main/"
          "export/nuvio-collection-fr.json")


def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "kovelyx-ci"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return response.status, response.geturl(), response.read()


def tmdb_ids(kind):
    """Liste publique quotidienne de TMDB (la dernière disponible)."""
    today = datetime.datetime.now(datetime.timezone.utc).date()
    for age in range(4):
        day = today - datetime.timedelta(days=age)
        try:
            body = get(f"https://files.tmdb.org/p/exports/{kind}_ids_{day:%m_%d_%Y}.json.gz")[2]
        except urllib.error.HTTPError:
            continue
        rows = [json.loads(line) for line in gzip.decompress(body).splitlines() if line.strip()]
        return {row["id"]: row["name"] for row in rows}
    raise SystemExit(f"Export TMDB {kind} introuvable")


def trakt_state(list_id):
    for attempt in range(3):
        try:
            get(f"https://trakt.tv/lists/{list_id}")
            return "ok"
        except urllib.error.HTTPError as error:
            if error.code in (404, 410):
                return "absente"
            state = f"HTTP {error.code}"
        except OSError as error:
            state = type(error).__name__
        time.sleep(5 * (attempt + 1))
    return state


def main():
    users = collections.defaultdict(set)
    for collection in json.loads(get(EXPORT)[2]):
        for folder in collection["folders"]:
            for source in folder.get("sources", []):
                place = f"{collection['title']} › {folder['title']}"
                if source.get("tmdbSourceType") in ("COLLECTION", "COMPANY"):
                    users[source["tmdbSourceType"], source["tmdbId"]].add(place)
                elif source.get("provider") == "trakt":
                    users["TRAKT", source["traktListId"]].add(place)
    missing = []
    for kind, export in (("COLLECTION", "collection"), ("COMPANY", "production_company")):
        wanted = [key for key in users if key[0] == kind]
        known = tmdb_ids(export)
        absent = [key for key in wanted if key[1] not in known]
        print(f"{kind}: {len(wanted) - len(absent)}/{len(wanted)} présents chez TMDB")
        missing += absent
    lists = [key for key in users if key[0] == "TRAKT"]
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        states = dict(zip(lists, pool.map(lambda key: trakt_state(key[1]), lists)))
    print("TRAKT:", dict(collections.Counter(states.values())), f"sur {len(lists)} listes")
    missing += [key for key, state in states.items() if state == "absente"]
    # Trakt peut refuser les robots : ce n'est ni une réussite ni une liste absente.
    unknown = [key for key, state in states.items() if state not in ("ok", "absente")]
    if unknown:
        print(f"::warning::{len(unknown)} listes Trakt non vérifiables depuis GitHub")
    for key in missing:
        print("ABSENT", *key, "|", "; ".join(sorted(users[key])))
    return bool(missing)


if __name__ == "__main__":
    sys.exit(main())
