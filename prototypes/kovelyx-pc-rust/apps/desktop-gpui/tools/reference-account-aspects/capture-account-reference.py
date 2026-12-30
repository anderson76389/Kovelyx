#!/usr/bin/env python3
"""Offline, disposable component capture from the exact public Linux release."""
import argparse
import ctypes
import errno
import hashlib
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile

TAG = "0.1.44-beta"
DEB_SHA = "f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c"
PINNED = {
    "kotlin-compiler-embeddable.jar": "cf97161430683fb9af96dc6a7017ffae1fe8737b80d12eee11f2fe3e76f8ded8",
    "kotlin-compose-compiler-plugin-embeddable.jar": "e6fc101fd0b8592911de57f96a75b09e0b6158eaccbc71ddd6ca82e05e0386a2",
    "kotlin-daemon-embeddable.jar": "eef72cf8f17e6d98d33e5b7c7e1cab31a1cf5fc34084dd5e563e7b1f3ef53435",
    "kotlin-reflect.jar": "b4aac2a4686ffdc110602ce153e4a90ffd7f37fa86fcca9d3b3aa39c08f8c2fc",
    "kotlin-script-runtime.jar": "fc5a19df78be445d84e8352e0d01098a6a8181324aa50c6f7bf850338e81e1b4",
    "kotlinx-coroutines-test-jvm.jar": "d4f7ee71da708af4719dceb6d3200c8f9dc5146ea1a812cb628ed53c64196f96",
}
MATRIX = ["1280x720","1280x800","1024x768","1680x720","2560x720","700x576","1024x576"]

def verify(path, expected):
    with path.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    if actual != expected:
        raise SystemExit(f"Unexpected digest: {path.name}")

def offline():
    """Add a one-way kernel restriction; do not launch if isolation fails."""
    lib = ctypes.CDLL("libseccomp.so.2")
    lib.seccomp_init.argtypes = [ctypes.c_uint32]
    lib.seccomp_init.restype = ctypes.c_void_p
    lib.seccomp_syscall_resolve_name.argtypes = [ctypes.c_char_p]
    lib.seccomp_syscall_resolve_name.restype = ctypes.c_int
    lib.seccomp_rule_add.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int, ctypes.c_uint]
    lib.seccomp_rule_add.restype = ctypes.c_int
    lib.seccomp_load.argtypes = [ctypes.c_void_p]
    lib.seccomp_load.restype = ctypes.c_int
    lib.seccomp_release.argtypes = [ctypes.c_void_p]
    lib.seccomp_release.restype = None
    ctx = lib.seccomp_init(0x7fff0000)
    if not ctx:
        raise SystemExit("Unable to create offline filter")
    try:
        for name in (b"socket", b"io_uring_setup"):
            nr = lib.seccomp_syscall_resolve_name(name)
            if nr < 0 or lib.seccomp_rule_add(ctx, 0x00050000 | errno.EPERM, nr, 0):
                raise SystemExit("Unable to install required offline rule")
        if lib.seccomp_load(ctx):
            raise SystemExit("Unable to load required offline filter")
    finally:
        lib.seccomp_release(ctx)
    for family in (socket.AF_INET, socket.AF_INET6, socket.AF_UNIX):
        try:
            with socket.socket(family, socket.SOCK_STREAM):
                pass
        except PermissionError as exc:
            if exc.errno == errno.EPERM:
                continue
        raise SystemExit("Socket denial preflight failed")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", choices=[TAG], default=TAG)
    parser.add_argument("--deb", type=Path, required=True)
    parser.add_argument("--compiler-cache", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--suite", choices=["all","matrix","compact","edit"], default="all")
    parser.add_argument("--surface", choices=["account","addons"], default="account",
                        help="Official reference surface (account default unchanged)")
    parser.add_argument("--sizes", nargs="+", help="Matrix-only custom viewports WxH")
    args = parser.parse_args()
    if args.surface=="addons" and args.suite not in ("all","matrix"):
        parser.error("Addons uses the matrix suite only")
    sizes = args.sizes or MATRIX
    if args.sizes and args.suite not in ("matrix","all"):
        parser.error("--sizes only selects matrix viewports")
    for value in sizes:
        if not re.fullmatch(r"[1-9][0-9]{2,3}x[1-9][0-9]{2,3}", value):
            parser.error("Expected viewport WxH in pixels")
        w, h = map(int,value.split("x"))
        if w<320 or h<240 or w>3840 or h>2160:
            parser.error("Viewport outside capture limits")
    if len(set(sizes)) != len(sizes):
        parser.error("Duplicate viewports")
    deb, cache, out = (p.resolve(strict=True) for p in (args.deb,args.compiler_cache,args.output))
    if not out.is_dir() or any(out.iterdir()):
        parser.error("--output must be an existing empty directory")
    verify(deb, DEB_SHA)
    for name,digest in PINNED.items():
        verify(cache/name,digest)
    os.umask(0o077)
    offline()
    print(f"Verified release {TAG} and compiler digests; IPv4, IPv6 and Unix socket creation denied.",flush=True)
    root = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix="nuvio-public-reference-") as directory:
        temp = Path(directory)
        home = temp/"home"
        home.mkdir()
        scratch = temp/"tmp"
        scratch.mkdir()
        env={"PATH":"/usr/bin:/bin","HOME":str(home),"LANG":"C.UTF-8","TMPDIR":str(scratch),
             **{k:str(home/v) for k,v in (("XDG_DATA_HOME","share"),("XDG_STATE_HOME","state"),
                ("XDG_CONFIG_HOME","config"),("XDG_CACHE_HOME","cache"))}}
        def run(argv, timeout):
            subprocess.run([str(x) for x in argv],check=True,timeout=timeout,env=env,
                           cwd=temp,stdin=subprocess.DEVNULL,close_fds=True)
        run(["dpkg-deb","-x",deb,temp/"package"],120)
        lib=temp/"package/opt/nuvio/lib"
        app, runtime = lib/"app",lib/"runtime"
        (runtime/"bin").mkdir(exist_ok=True)
        java=runtime/"bin/java"
        run(["cc", root/"java-launch.c", "-L"+str(runtime/"lib"), "-Wl,-rpath,$ORIGIN/../lib", "-ljli","-o",java],30)
        cp=":".join(str(p) for p in sorted(app.glob("*.jar")))+":"+str(cache/"kotlinx-coroutines-test-jvm.jar")
        compiler_cp=":".join(str(cache/p) for p in PINNED if p.startswith("kotlin-"))
        vm=["--enable-native-access=ALL-UNNAMED","-Xmx1g","-Djava.awt.headless=true",
            "-Duser.home="+str(home),"-Djava.io.tmpdir="+str(scratch),
            "-Duser.language=en","-Duser.country=US","-Duser.timezone=UTC"]
        fixture=temp/"reference.jar"
        reference_class="AccountReference" if args.surface=="account" else "AddonsReference"
        run([java,*vm,"-cp",cp+":"+compiler_cp,"org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
             "-no-stdlib","-no-reflect","-jvm-target","25",
             "-Xplugin="+str(cache/"kotlin-compose-compiler-plugin-embeddable.jar"),
             "-cp",cp,"-d",fixture,root/(reference_class+".kt")],120)
        suites=(["matrix"] if args.surface=="addons" else
                ["matrix","compact","edit"] if args.suite=="all" else [args.suite])
        for suite in suites:
            suite_home=temp/("home-"+suite)
            suite_home.mkdir()
            env.update({"HOME":str(suite_home), **{k:str(suite_home/v) for k,v in (
                ("XDG_DATA_HOME","share"),("XDG_STATE_HOME","state"),
                ("XDG_CONFIG_HOME","config"),("XDG_CACHE_HOME","cache"))}})
            suite_vm=[arg if not arg.startswith("-Duser.home=") else "-Duser.home="+str(suite_home) for arg in vm]
            target=out/suite
            target.mkdir()
            dimensions=sizes if suite=="matrix" else ["360x640","700x576"] if suite=="compact" else ["700x576"]
            run([java,*suite_vm,"-Dhttp.proxyHost=127.0.0.1","-Dhttp.proxyPort=1",
                 "-Dhttps.proxyHost=127.0.0.1","-Dhttps.proxyPort=1",
                 "-cp",f"{app}:{cp}:{fixture}",reference_class+"Kt",target,suite,*dimensions],240)
    print("Capture complete (released components, not OS window launch).")

if __name__=="__main__":
    main()
