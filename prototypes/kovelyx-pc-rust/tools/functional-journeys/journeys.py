"""Execute only discovered real_desktop_ ignored tests in the isolated native harness."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

from parse_results import discover, emit, safe_text, verify, verify_single

BATCH_TIMEOUT=900
INDEPENDENT_TOTAL_TIMEOUT=900
INDEPENDENT_CASE_TIMEOUT=120

def digest(p):
    with p.open("rb") as f: return hashlib.file_digest(f,"sha256").hexdigest()

def select_binary(cargo_output, target):
    entries=set()
    target=Path(target).resolve(strict=True)
    for line in Path(cargo_output).read_text().splitlines():
        msg=json.loads(line)
        obj=msg.get("target",{})
        if (msg.get("reason")=="compiler-artifact" and obj.get("name")=="nuvio-gpui"
                and obj.get("kind")==["bin"] and msg.get("profile",{}).get("test") is True
                and msg.get("executable")):
            entries.add(msg["executable"])
    if len(entries)!=1: raise ValueError("unexpected-native-test-executable-count")
    raw=Path(entries.pop())
    exe=raw.resolve(strict=True)
    if raw != exe or not exe.is_relative_to(target) or not exe.is_file() or not os.access(exe,os.X_OK):
        raise ValueError("invalid-native-test-executable")
    return exe

def command(args, stdout, stderr, timeout, env=None):
    if stdout==stderr: raise ValueError("identical-output-paths")
    with stdout.open("xb") as out, stderr.open("xb") as err:
        return subprocess.run(args, stdout=out, stderr=err, timeout=timeout, env=env).returncode

def ensure_digest(exe,expected):
    if digest(exe)!=expected: raise ValueError("test-executable-changed")

def safe_error(err):
    # Only parser's fixed reason strings; never put exception contents/logs in receipts.
    known={"duplicate-result","unexpected-result","malformed-result","incomplete-run",
           "inconsistent-summary","output-too-large","invalid-discovery-identifiers",
           "malformed-single-result","unexpected-terse-marker-count","incomplete-single-run",
           "inconsistent-single-summary","invalid-single-identifier","test-executable-changed",
           "discovery-receipt-too-large"}
    return str(err) if type(err) is ValueError and str(err) in known else "invalid-or-incomplete-test-evidence"

def evidence_copy(source,destination):
    if source.is_symlink() or not source.is_file() or not 0<source.stat().st_size<=64*1024*1024:
        raise ValueError("invalid-synthetic-medium")
    shutil.copyfile(source,destination)
    if digest(source)!=digest(destination): raise ValueError("synthetic-medium-changed")

def independent(exe, expected, binary_sha, scratch, media, media_sha):
    deadline=time.monotonic()+INDEPENDENT_TOTAL_TIMEOUT
    entries=[]
    branch=scratch/"independent"
    branch.mkdir(mode=0o700)
    integrity_lost=False
    for index,name in enumerate(expected):
        if integrity_lost:
            entries.append({"identifier":name,"passed":False,"status":"not-run-integrity-lost"})
            continue
        if time.monotonic()>=deadline:
            entries.append({"identifier":name,"passed":False,"status":"not-run-budget"})
            continue
        try:
            ensure_digest(exe,binary_sha)
            for filename,expected_sha in media_sha.items():
                if digest(media/filename)!=expected_sha: raise ValueError("synthetic-medium-changed")
        except (OSError,ValueError):
            integrity_lost=True
            entries.append({"identifier":name,"passed":False,"status":"not-run-integrity-lost"})
            continue
        one=branch/f"{index:04d}"; one.mkdir(mode=0o700)
        try:
            for key,folder in (("HOME","home"),("TMPDIR","tmp"),("XDG_CONFIG_HOME","config"),
                               ("XDG_CACHE_HOME","cache"),("XDG_DATA_HOME","data"),
                               ("XDG_STATE_HOME","state"),("XDG_RUNTIME_DIR","runtime")):
                (one/folder).mkdir(mode=0o700)
            env=dict(os.environ)
            for key,folder in (("HOME","home"),("TMPDIR","tmp"),("XDG_CONFIG_HOME","config"),
                               ("XDG_CACHE_HOME","cache"),("XDG_DATA_HOME","data"),
                               ("XDG_STATE_HOME","state"),("XDG_RUNTIME_DIR","runtime")):
                env[key]=str(one/folder)
            env["NUVIO_APP_SMOKE_DIR"]=str(one)
            evidence_copy(media/"clip.mp4",one/"clip.mp4")
            evidence_copy(media/"chapters.txt",one/"chapters.txt")
            remaining=deadline-time.monotonic()
            if remaining<=0:
                entries.append({"identifier":name,"passed":False,"status":"not-run-budget"})
                continue
            rc=command([str(exe),"--exact","--ignored","--test-threads=1","--format","terse",
                       "--color","never",name],one/"stdout.txt",one/"stderr.txt",
                       min(INDEPENDENT_CASE_TIMEOUT,remaining),env=env)
            ensure_digest(exe,binary_sha)
            row=verify_single(name,safe_text(one/"stdout.txt"),rc)
            row["status"]="passed" if row["passed"] else "failed"
            entries.append(row)
        except subprocess.TimeoutExpired:
            entries.append({"identifier":name,"passed":False,"status":"timeout"})
        except (OSError,ValueError,TypeError) as err:
            if str(err) in ("test-executable-changed","synthetic-medium-changed"):
                integrity_lost=True
            entries.append({"identifier":name,"passed":False,"status":"invalid-or-incomplete-evidence"})
    count=sum(row["passed"] for row in entries)
    return {"scope":"separate exact-filter isolated process per discovered identifier; not a batch result",
            "passed":count==len(expected) and not integrity_lost,"integrity_preserved":not integrity_lost,"discovered":len(expected),"passed_count":count,
            "unverified_count":len(expected)-count,"journeys":entries}

def main():
    if len(sys.argv)==4 and sys.argv[1]=="select":
        print(select_binary(sys.argv[2],sys.argv[3]))
        return 0
    if len(sys.argv)!=5 or sys.argv[1]!="run": raise ValueError("usage")
    exe=Path(sys.argv[2]).resolve(strict=True)
    scratch=Path(sys.argv[3]).resolve(strict=True)
    initial=sys.argv[4]
    if re.fullmatch(r"[a-f0-9]{64}",initial) is None: raise ValueError("bad-expected-digest")
    ensure_digest(exe,initial)
    start=time.monotonic()
    listing=scratch/"test-list.txt"
    output=scratch/"test-results.txt"
    if command([str(exe),"--list","--ignored","--color","never","real_desktop_"],listing,
               scratch/"test-list.stderr",30)!=0:
        raise ValueError("discovery-exit-nonzero")
    expected=discover(safe_text(listing))
    ensure_digest(exe,initial)
    # Reserve untouched synthetic inputs before the combined run.
    media=scratch/"independent-input"
    media.mkdir(mode=0o700)
    evidence_copy(scratch/"clip.mp4",media/"clip.mp4")
    evidence_copy(scratch/"chapters.txt",media/"chapters.txt")
    media_sha={filename:digest(media/filename) for filename in ("clip.mp4","chapters.txt")}
    parse_unresolved=False
    rc=None
    try:
        rc=command([str(exe),"--ignored","--test-threads=1","--format","pretty","--color","never",
                    "real_desktop_"],output,scratch/"test-results.stderr",BATCH_TIMEOUT)
        ensure_digest(exe,initial)
        summary=verify(expected,safe_text(output),rc)
    except subprocess.TimeoutExpired:
        summary={"passed":False,"discovered":len(expected),"status":"timeout"}
    except (OSError,ValueError,TypeError) as err:
        summary={"passed":False,"discovered":len(expected),"status":"unresolved",
                 "exit_code":rc,"error":safe_error(err)}
        # Only actual malformed/undecodable batch evidence is eligible for the separate
        # exact-run proof. No rerun after binary mutation or a successfully parsed failure.
        parse_unresolved=rc is not None and safe_error(err)!="test-executable-changed"
    secondary=None
    if parse_unresolved:
        try:
            ensure_digest(exe,initial)
            secondary=independent(exe,expected,initial,scratch,media,media_sha)
        except (OSError,ValueError):
            secondary={"passed":False,"status":"not-established"}
    final=digest(exe)
    unchanged=initial==final
    result={"scope":"combined positive native journey suite; independent proof never changes batch status",
            "passed":summary["passed"] and unchanged,"discovered":len(expected),
            "combined":summary,"independent_exact":secondary,
            "binary_sha256":initial,"binary_unchanged":unchanged,
            "elapsed_ms":round((time.monotonic()-start)*1000)}
    emit(result)
    return 0 if result["passed"] else 1

if __name__=="__main__":
    try: sys.exit(main())
    except subprocess.TimeoutExpired:
        emit({"passed":False,"error":"test-command-timeout"})
        sys.exit(1)
    except (OSError,ValueError,TypeError) as err:
        emit({"passed":False,"error":safe_error(err)})
        sys.exit(1)
