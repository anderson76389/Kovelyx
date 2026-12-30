"""Start the synthetic reference harness with no socket() or io_uring_setup syscall.
Linux only. No fallback if isolation is unavailable; never conveys a screenshot.
"""
import ctypes
import errno
import os
import resource
import socket
import sys
def require(ok):
    if not ok: raise SystemExit("Required offline isolation unavailable; original not launched.")
def main(args):
    require(bool(args) and os.path.isabs(args[0]))
    lib=ctypes.CDLL("libseccomp.so.2")
    lib.seccomp_init.argtypes=[ctypes.c_uint32];lib.seccomp_init.restype=ctypes.c_void_p
    lib.seccomp_syscall_resolve_name.argtypes=[ctypes.c_char_p];lib.seccomp_syscall_resolve_name.restype=ctypes.c_int
    lib.seccomp_rule_add.argtypes=[ctypes.c_void_p,ctypes.c_uint32,ctypes.c_int,ctypes.c_uint];lib.seccomp_rule_add.restype=ctypes.c_int
    lib.seccomp_load.argtypes=[ctypes.c_void_p];lib.seccomp_load.restype=ctypes.c_int
    lib.seccomp_release.argtypes=[ctypes.c_void_p];lib.seccomp_release.restype=None
    ctx=lib.seccomp_init(0x7fff0000);require(ctx)
    try:
        for name in (b"socket",b"io_uring_setup"):
            nr=lib.seccomp_syscall_resolve_name(name)
            require(nr>=0 and lib.seccomp_rule_add(ctx,0x00050000|errno.EPERM,nr,0)==0)
        require(lib.seccomp_load(ctx)==0)
    finally:lib.seccomp_release(ctx)
    for family in (socket.AF_INET,socket.AF_INET6,socket.AF_UNIX):
        try:
            with socket.socket(family,socket.SOCK_STREAM):pass
        except PermissionError as e:require(e.errno==errno.EPERM)
        else:require(False)
    ceiling=resource.getrlimit(resource.RLIMIT_NOFILE)[1]
    require(isinstance(ceiling,int) and 3<=ceiling<=2147483647)
    os.closerange(3,ceiling)
    print("Blocked socket creation and io_uring_setup; launching isolated reference.",flush=True)
    os.execv(args[0],args)
if __name__=="__main__":main(sys.argv[1:])
