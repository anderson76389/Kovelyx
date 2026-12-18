#!/usr/bin/env python3
"""Pin the existing owner without changing D1 rows or logging account identities."""
from pathlib import Path
import hashlib
import json
import os
import re
import subprocess
import tempfile
from datetime import datetime, timezone
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]

def require(ok, message):
    if not ok:
        raise RuntimeError(message)

def select_owner(rows, explicit="", previous=""):
    """Never silently pick the first account or change a previously pinned owner."""
    ids = [row.get("id") for row in rows]
    if previous:
        require(not explicit or previous == explicit, "Propriétaire existant différent ; déploiement refusé.")
        explicit = previous
    if explicit:
        require(explicit in ids, "Compte propriétaire introuvable ; aucune modification.")
        owner = explicit
    else:
        require(len(ids) == 1, "Plusieurs comptes ou aucun compte : renseigner le secret KOVELYX_OWNER_USER_ID avant déploiement.")
        owner = ids[0]
    require(isinstance(owner, str) and re.fullmatch(r"[a-zA-Z0-9_-]{1,128}", owner),
            "Identité propriétaire invalide.")
    return owner

def owner_ready(url):
    # The public endpoint may deny the default urllib client. Identify this
    # probe just like the control-plane client, without sending its credentials.
    request = Request(url, headers={"User-Agent": "Kovelyx-private-owner",
                                    "Accept": "application/json", "Cache-Control": "no-cache"})
    with urlopen(request, timeout=12) as response:
        ready = json.load(response)
    return (isinstance(ready, dict) and ready.get("service") == "Kovelyx Cloud"
            and ready.get("status") == "ok" and ready.get("ownerOnly") is True
            and ready.get("registrationOpen") is False and ready.get("tmdbLockSchema") == 1)

def main():
    account = os.environ.get("CLOUDFLARE_ACCOUNT_ID", "").strip()
    database = os.environ.get("KOVELYX_D1_DATABASE_ID", "").strip()
    token = os.environ.get("CLOUDFLARE_API_TOKEN", "").strip()
    explicit = os.environ.get("KOVELYX_OWNER_USER_ID", "").strip()
    require(bool(token) and re.fullmatch(r"[a-fA-F0-9]{32}", account)
            and re.fullmatch(r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}", database),
            "Accès Cloudflare incomplet ; aucun déploiement.")
    backup_dir = Path(os.environ["BACKUP_OUTPUT_DIR"])
    manifest = json.loads((backup_dir / "manifest.json").read_text())
    require(manifest.get("validation_status") == "passed" and
            manifest.get("format") == "CMS-AES-256-GCM-RSA4096" and
            manifest.get("source_sha") == os.environ.get("GITHUB_SHA") and
            manifest.get("run_id") == os.environ.get("GITHUB_RUN_ID"),
            "Sauvegarde chiffrée vérifiée du présent déploiement obligatoire.")
    require(manifest.get("target_fingerprint") ==
            hashlib.sha256((account.lower()+":"+database.lower()).encode()).hexdigest(),
            "La sauvegarde ne correspond pas à la base de production.")
    require(hashlib.sha256((backup_dir / "kovelyx-d1.sql.cms").read_bytes()).hexdigest()
            == manifest.get("encrypted_sha256"), "Sauvegarde chiffrée non intègre.")
    require(0 <= (datetime.now(timezone.utc) - datetime.fromisoformat(
            manifest["created_at"])).total_seconds() < 1800, "Sauvegarde trop ancienne.")
    base = "https://api.cloudflare.com/client/v4/accounts/" + account

    def api(path, payload=None):
        request = Request(base+path, data=None if payload is None else json.dumps(payload).encode(),
                          headers={"Authorization":"Bearer "+token, "Accept":"application/json",
                                   "Content-Type":"application/json","User-Agent":"Kovelyx-private-owner"})
        with urlopen(request, timeout=30) as response:
            result = json.load(response)
        require(result.get("success") is True, "Réponse Cloudflare non validée.")
        return result["result"]

    def settings():
        return api("/workers/scripts/kovelyx-cloud/settings").get("bindings", [])

    original = settings()
    require([str(b.get("database_id") or b.get("id") or "").lower()
             for b in original if b.get("name") == "DB" and b.get("type") == "d1"] == [database.lower()],
            "Le Worker ne pointe pas vers la base attendue.")
    require(any(b.get("name") == "BETTER_AUTH_SECRET" and b.get("type") == "secret_text"
                for b in original), "Secret Better Auth absent.")
    owner_binding = next((b for b in original if b.get("name") == "KOVELYX_OWNER_USER_ID"), None)
    if owner_binding:
        require(owner_binding.get("type") == "plain_text" and bool(owner_binding.get("text")),
                "Propriétaire déjà configuré comme secret : vérifier manuellement avant de le remplacer.")
    previous = owner_binding.get("text", "") if owner_binding else ""
    if explicit or previous:
        sql, params = 'SELECT id FROM "user" WHERE id=? LIMIT 2', [previous or explicit]
    else:
        sql, params = 'SELECT id FROM "user" LIMIT 2', []
    result = api("/d1/database/"+database+"/query", {"sql":sql, "params":params})
    require(isinstance(result,list) and len(result)==1 and result[0].get("success") is True,
            "Compte existant non vérifiable.")
    rows = result[0].get("results", [])
    owner = select_owner(rows, explicit, previous)
    if not (explicit or previous):
        require(manifest.get("counts", {}).get("tables", {}).get("user") == 1,
                "La sauvegarde ne confirme pas un compte unique.")
    # Owner is an opaque account ID, not an email/password. It stays in the
    # Worker binding only; never put it in tracked files, artifact or logs.
    print("Compte propriétaire existant vérifié ; sauvegarde validée. Aucun compte supprimé.", flush=True)
    source = (ROOT / "wrangler.toml").read_text()
    require(source.count("REPLACE_WITH_YOUR_D1_DATABASE_ID")==1,"Configuration D1 inattendue.")
    # Keep temporary configuration beside src/ so Wrangler resolves the entry.
    fd, filename = tempfile.mkstemp(prefix=".wrangler-owner-",suffix=".toml",dir=ROOT)
    config=Path(filename)
    try:
        with os.fdopen(fd,"w") as file:
            file.write(source.replace("REPLACE_WITH_YOUR_D1_DATABASE_ID",database))
        result = subprocess.run(["npx","--no-install","wrangler","deploy","--keep-vars",
                                 "--config",str(config),"--var","KOVELYX_REGISTRATION_OPEN:false",
                                 "--var","KOVELYX_OWNER_USER_ID:"+owner],
                                cwd=ROOT, capture_output=True, timeout=180)
        require(result.returncode == 0, "Déploiement Worker refusé ; sortie privée non publiée.")
    finally:
        config.unlink(missing_ok=True)
    after = {b["name"]: b for b in settings() if "name" in b}
    require(after.get("KOVELYX_OWNER_USER_ID",{}).get("text") == owner,
            "L'identité propriétaire déployée n'est pas confirmée.")
    require(after.get("KOVELYX_REGISTRATION_OPEN",{}).get("text") == "false",
            "Les inscriptions fermées ne sont pas confirmées.")
    for b in original:
        if b.get("name") not in ("KOVELYX_OWNER_USER_ID","KOVELYX_REGISTRATION_OPEN") and b.get("type") in ("plain_text","json","secret_text","d1"):
            require(after.get(b.get("name")) == b, "Un autre réglage du Worker a changé ; contrôler la production.")
    # Confirm that authenticated clients can rely on the new lock before
    # reporting success. This probe has no account data or credentials.
    import time
    url = os.environ["KOVELYX_CLOUDFLARE_URL"].rstrip("/") + "/ready"
    for attempt in range(6):
        try:
            if owner_ready(url):
                break
        except (OSError, ValueError):
            pass
        if attempt < 5:
            time.sleep(4)
    else:
        raise RuntimeError("Verrouillage TMDB non confirmé sur le Worker propriétaire.")
    print("Worker publié : compte propriétaire épinglé, inscriptions fermées, autres réglages préservés.", flush=True)

if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        # Never output API responses, opaque IDs, binding values or subprocess output.
        if isinstance(error,RuntimeError):
            print("::error::"+str(error))
        else:
            print("::error::Déploiement privé non confirmé ("+type(error).__name__+").")
        raise SystemExit(1)
