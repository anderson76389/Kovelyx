"""Read-only validation of effective pacman PACKAGE and trust signature policy."""
from dataclasses import dataclass, replace, asdict
import json
import os
from pathlib import Path
import subprocess
import sys

OFFICIAL = frozenset(("msys","ucrt64","mingw32","mingw64","clang32","clang64","clangarm64"))
CHECK = frozenset(("Never","Optional","Required"))
TRUST = frozenset(("TrustedOnly","TrustAll"))

class PolicyError(ValueError):
    pass

@dataclass(frozen=True)
class Policy:
    # Documented built-in default.
    package_check: str = "Required"
    package_trust: str = "TrustedOnly"
    database_check: str = "Required"
    database_trust: str = "TrustedOnly"

def resolve(tokens, inherited):
    """pacman.conf(5): process left to right, overlay only the specified component."""
    p=inherited
    for token in tokens.split():
        scopes=("package","database")
        for prefix,scope in (("Package","package"),("Database","database")):
            if token.startswith(prefix):
                token=token[len(prefix):]
                scopes=(scope,)
                break
        if token in CHECK: field="check"
        elif token in TRUST: field="trust"
        else: raise PolicyError("unknown signature directive")
        p=replace(p,**{scope+"_"+field:token for scope in scopes})
    return p

def assert_secure(p):
    if p.package_check!="Required" or p.package_trust!="TrustedOnly":
        raise PolicyError("packages must require signatures from fully trusted keys")
    # DatabaseOptional is supported by the upstream secure package policy used by MSYS2.
    # Do not silently relax the existing policy to skip DB checks or accept untrusted keys.
    if p.database_check not in ("Required","Optional") or p.database_trust!="TrustedOnly":
        raise PolicyError("database signatures must be checked when present, with trusted keys")

def validate(global_text, repos):
    # A successful query with empty repo output is documented inheritance. An empty
    # global report is ambiguous (query/version failure versus compiled default), so
    # require explicitly reported policy information rather than assume safety.
    if not global_text.strip(): raise PolicyError("empty global signature query")
    try:
        global_policy=resolve(global_text,Policy())
        assert_secure(global_policy)
    except PolicyError as err:
        raise PolicyError("global: "+str(err)) from None
    if not {"msys","ucrt64"} <= repos.keys() or not repos.keys() <= OFFICIAL:
        raise PolicyError("unexpected enabled repository set")
    result={}
    for repo in sorted(repos):
        try:
            result[repo]=resolve(repos[repo],global_policy)
            assert_secure(result[repo])
        except PolicyError as err:
            raise PolicyError(repo+": "+str(err)) from None
    return {"global":asdict(global_policy),"repositories":{
        name:asdict(value) for name,value in result.items()}}

def collect(query):
    global_text=query("SigLevel")
    names=query("--repo-list").split()
    if len(names)!=len(set(names)) or not set(names)<=OFFICIAL:
        raise PolicyError("unknown or duplicate repository")
    if not {"msys","ucrt64"}<=set(names):
        raise PolicyError("required official MSYS and UCRT repositories absent")
    overrides={n:query("--repo",n,"SigLevel") for n in names}
    return validate(global_text,overrides)

def main():
    if not (sys.platform=="win32" and os.environ.get("GITHUB_ACTIONS")=="true"
            and os.environ.get("GITHUB_REPOSITORY")=="haaihond/NuvioDesktop-rs"
            and os.environ.get("RUNNER_OS")=="Windows"
            and os.environ.get("RUNNER_ARCH")=="X64"):
        raise PolicyError("not a dedicated Windows runner")
    tool=Path(r"C:\msys64\usr\bin\pacman-conf.exe")
    if not tool.is_file() or tool.is_symlink(): raise PolicyError("official runner pacman-conf unavailable")
    env={"PATH":r"C:\msys64\usr\bin;C:\Windows\System32",
         "SystemRoot":os.environ["SystemRoot"],"LANG":"C","LC_ALL":"C","MSYSTEM":"MSYS"}
    def query(*args):
        try:
            result=subprocess.run([str(tool),*args],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                                  check=True,timeout=10)
        except (OSError,subprocess.CalledProcessError,subprocess.TimeoutExpired):
            raise PolicyError("pacman-conf query failed")
        if result.stderr.strip() or len(result.stdout)>65536:
            raise PolicyError("unexpected pacman-conf output")
        return result.stdout.decode("ascii","strict")
    result=collect(query)
    print(json.dumps({"passed":True,**result},sort_keys=True))
    return 0

if __name__=="__main__":
    try: sys.exit(main())
    except PolicyError as err:
        # Only fixed error reasons and allowlisted repository identifiers, not raw config.
        print(json.dumps({"passed":False,"error":str(err)},sort_keys=True))
        sys.exit(1)
    except (KeyError,UnicodeError):
        print('{"passed":false,"error":"effective signature policy not established"}')
        sys.exit(1)
