#!/usr/bin/env python3
"""Writes and checks the OpenSSL interop fixtures of the plugin crypto bridge.

The fixtures are TEST KEYS ONLY: they are generated here, published in the repository and must
never sign or protect anything real.

    python tools/plugin-crypto-fixtures.py generate   # new keys and OpenSSL signatures
    python tools/plugin-crypto-fixtures.py check      # OpenSSL re-checks every signature

`generate` writes the keys (PKCS#8 and SPKI DER) and OpenSSL's `dgst -sha256 -sign` signature of
the message for each case. It cannot write the bridge's own ECDSA signatures: run
`cargo test -p nuvio-engines plugin_signatures_interoperate_with_openssl`, copy the
`<case>.bridge_signature=` lines the failure prints into the file and run `check`, which verifies
every signature in the file (OpenSSL's and the bridge's) with `openssl dgst -sha256 -verify`.
The Rust test itself never needs OpenSSL.
"""

import subprocess
import sys
import tempfile
from pathlib import Path

FIXTURE = Path(__file__).resolve().parent.parent / "crates" / "nuvio-engines" / "testdata" / "plugin-crypto-interop.txt"
MESSAGE = b"nuvio plugin signature interop \x00\xff"

CASES = [
    ("rsa512", ["-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:512"]),
    ("rsa1024", ["-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:1024"]),
    ("rsa2048", ["-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048"]),
    ("rsa4096", ["-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:4096"]),
    ("rsa3072e3", ["-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:3072", "-pkeyopt", "rsa_keygen_pubexp:3"]),
    ("p256", ["-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"]),
    ("p384", ["-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-384"]),
    ("p521", ["-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-521"]),
]

HEADER = """\
# OpenSSL interop fixtures of the plugin crypto bridge (`__crypto_sign` / `__crypto_verify`).
# TEST KEYS ONLY. Generated with OpenSSL by tools/plugin-crypto-fixtures.py; never use them for
# anything real.
#
# Per case: `private` (PKCS#8 DER), `public` (SPKI DER), `openssl_signature` (`openssl dgst
# -sha256 -sign` of `message`: RSASSA-PKCS1-v1_5 or DER ECDSA) and, for ECDSA, `bridge_signature`
# (the bridge's deterministic RFC 6979 signature of `message`, accepted by `openssl dgst -sha256
# -verify`). Values are hex. Re-check them with `python tools/plugin-crypto-fixtures.py check`.
"""


def openssl(args, cwd):
    result = subprocess.run(["openssl", *args], cwd=cwd, capture_output=True)
    if result.returncode != 0:
        raise SystemExit(f"openssl {' '.join(args)} failed:\n{result.stdout.decode()}{result.stderr.decode()}")
    return result


def read_fixture():
    values = {}
    for line in FIXTURE.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        key, value = line.split("=", 1)
        values[key] = bytes.fromhex(value)
    return values


def generate():
    lines = [HEADER, f"message={MESSAGE.hex()}"]
    with tempfile.TemporaryDirectory() as tmp:
        cwd = Path(tmp)
        (cwd / "message.bin").write_bytes(MESSAGE)
        for name, keygen in CASES:
            openssl(["genpkey", *keygen, "-outform", "DER", "-out", "key.der"], cwd)
            # Some OpenSSL builds write the traditional encoding with `-outform DER`.
            openssl(["pkcs8", "-topk8", "-nocrypt", "-inform", "DER", "-in", "key.der", "-outform", "DER", "-out", "private.der"], cwd)
            openssl(["pkey", "-inform", "DER", "-in", "private.der", "-pubout", "-outform", "DER", "-out", "public.der"], cwd)
            openssl(["dgst", "-sha256", "-keyform", "DER", "-sign", "private.der", "-out", "signature.bin", "message.bin"], cwd)
            lines.append(f"{name}.private={(cwd / 'private.der').read_bytes().hex()}")
            lines.append(f"{name}.public={(cwd / 'public.der').read_bytes().hex()}")
            lines.append(f"{name}.openssl_signature={(cwd / 'signature.bin').read_bytes().hex()}")
    FIXTURE.parent.mkdir(parents=True, exist_ok=True)
    FIXTURE.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {FIXTURE}; now add the bridge ECDSA signatures and run `check`")


def check():
    values = read_fixture()
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        cwd = Path(tmp)
        (cwd / "message.bin").write_bytes(values["message"])
        for name, _ in CASES:
            (cwd / "public.der").write_bytes(values[f"{name}.public"])
            for kind in ("openssl_signature", "bridge_signature"):
                signature = values.get(f"{name}.{kind}")
                if signature is None:
                    if kind == "bridge_signature" and name.startswith("p"):
                        print(f"{name}.{kind}: missing")
                        failures += 1
                    continue
                (cwd / "signature.bin").write_bytes(signature)
                result = subprocess.run(
                    ["openssl", "dgst", "-sha256", "-keyform", "DER", "-verify", "public.der", "-signature", "signature.bin", "message.bin"],
                    cwd=cwd,
                    capture_output=True,
                )
                ok = result.returncode == 0 and b"Verified OK" in result.stdout
                print(f"{name}.{kind}: {'Verified OK' if ok else 'FAILED'}")
                failures += 0 if ok else 1
    if failures:
        raise SystemExit(f"{failures} signature(s) failed")


if __name__ == "__main__":
    if len(sys.argv) != 2 or sys.argv[1] not in ("generate", "check"):
        raise SystemExit(__doc__)
    generate() if sys.argv[1] == "generate" else check()
