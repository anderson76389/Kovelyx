"""Private loopback and filesystem preflight. Does not send external requests."""
import errno
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile

PROBE = """
import errno, pathlib, socket, sys
root, outside, port = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), int(sys.argv[3])
(root / "write-ok").write_text("ok")
try:
    (outside / "read-forbidden").read_text()
except OSError as err:
    if err.errno not in (errno.EPERM, errno.EACCES): raise
else:
    raise SystemExit("restricted directory was readable")
try:
    (outside / "write-forbidden").write_text("forbidden")
except OSError as err:
    if err.errno not in (errno.EPERM, errno.EACCES): raise
else:
    raise SystemExit("byte write escaped the private directory")
try:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as conn:
        conn.settimeout(1)
        conn.connect(("127.0.0.1", port))
except OSError as err:
    if err.errno not in (errno.EPERM, errno.EACCES): raise
else:
    raise SystemExit("network connect was allowed")
"""
def main():
    profile, root, forbidden = map(Path, sys.argv[1:])
    assert root.is_absolute() and forbidden.is_absolute()
    assert root != forbidden and not forbidden.is_relative_to(root)
    (forbidden / "read-forbidden").write_text("synthetic restricted fixture")
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        port = listener.getsockname()[1]
        subprocess.run(["/usr/bin/sandbox-exec", "-f", str(profile), sys.executable,
                        "-I", "-B", "-c", PROBE, str(root), str(forbidden), str(port)],
                       check=True, timeout=10,
                       env={"PATH": "/usr/bin:/bin", "HOME": str(root / "home"),
                            "TMPDIR": str(root / "tmp"), "PYTHONDONTWRITEBYTECODE": "1"})
    assert (root / "write-ok").read_text() == "ok"
    assert not (forbidden / "write-forbidden").exists()
    print("Process sandbox preflight: scratch writes allowed, outside read/write and loopback TCP connect denied.")
if __name__ == "__main__":
    main()
