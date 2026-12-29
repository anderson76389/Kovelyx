#!/usr/bin/env python3
"""Vérifie sans clé que les sagas, studios et listes Trakt de Ma-Collection existent encore."""
import collections
import concurrent.futures
import datetime
import gzip
import json
import sys
import urllib.error
import urllib.request

EXPORT = ("https://raw.githubusercontent.com/anderson76389/Ma-Collection/main/"
          "export/nuvio-collection-fr.json")


def get(url, timeout=30):
    request = urllib.request.Request(url, headers={"User-Agent": "kovelyx-ci"})
    with urllib.request.urlopen(request, timeout=timeout) as response:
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
    try:
        get(f"https://trakt.tv/lists/{list_id}", timeout=8)
        return "ok"
    except urllib.error.HTTPError as error:
        return "absente" if error.code in (404, 410) else f"HTTP {error.code}"
    except OSError as error:
        return type(error).__name__


def trakt_states(lists):
    """Si Trakt refuse les premières demandes, ne pas insister sur les autres."""
    first = {key: trakt_state(key[1]) for key in lists[:5]}
    if not any(state in ("ok", "absente") for state in first.values()):
        return first | {key: "non demandée" for key in lists[5:]}
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        return first | dict(zip(lists[5:], pool.map(lambda key: trakt_state(key[1]), lists[5:])))


def main():
    users = collections.defaultdict(set)
    titles = collections.defaultdict(set)
    for collection in json.loads(get(EXPORT)[2]):
        for folder in collection["folders"]:
            for source in folder.get("sources", []):
                place = f"{collection['title']} › {folder['title']}"
                if source.get("tmdbSourceType") in ("COLLECTION", "COMPANY"):
                    key = source["tmdbSourceType"], source["tmdbId"]
                    users[key].add(place)
                    titles[key].add((source.get("title") or folder["title"]).strip())
                elif source.get("provider") == "trakt":
                    users["TRAKT", source["traktListId"]].add(place)
    missing = []
    for kind, export in (("COLLECTION", "collection"), ("COMPANY", "production_company")):
        wanted = [key for key in users if key[0] == kind]
        known = tmdb_ids(export)
        absent = [key for key in wanted if key[1] not in known]
        print(f"{kind}: {len(wanted) - len(absent)}/{len(wanted)} présents chez TMDB", flush=True)
        missing += absent
        if kind == "COLLECTION":
            print("DIAG", [(i, n) for i, n in known.items() if any(w in n.casefold() for w in ("unbreakable", "incassable", "eastrail", "shyamalan"))])
        for key in absent:
            # Un remplaçant porte souvent le même nom sous un autre identifiant.
            names = {source_name.casefold() for source_name in titles[key]}
            print("Même nom :", key[1], [(i, n) for i, n in known.items()
                                         if any(name in n.casefold() for name in names)][:10])
    lists = [key for key in users if key[0] == "TRAKT"]
    states = trakt_states(lists)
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
