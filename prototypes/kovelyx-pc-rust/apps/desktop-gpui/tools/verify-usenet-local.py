#!/usr/bin/env python3
"""Exercise the real sidecar only against a generated loopback Newznab/NNTP fixture."""
import argparse
from datetime import datetime, timezone
from email.utils import format_datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import socketserver
import subprocess
import tempfile
import threading
import urllib.parse
from xml.sax.saxutils import escape
import zlib

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary", type=Path)
parser.add_argument("command", nargs=argparse.REMAINDER)
args = parser.parse_args()
binary = args.binary.resolve(strict=True)
command = args.command[1:] if args.command[:1] == ["--"] else args.command
if not command:
    parser.error("Provide the native verification command after --")

with tempfile.TemporaryDirectory(prefix="nuvio-usenet-generated-") as directory:
    root = Path(directory)
    cache = root / "cache"
    cache.mkdir()
    filename = "Fixture.Movie.2026.1080p.WEB-DL.mkv"
    fixture = root / filename
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=128x72:rate=8",
                    "-t", "2", "-c:v", "mpeg4", "-q:v", "6", str(fixture)], check=True)
    data = fixture.read_bytes()
    article = bytearray()
    for start in range(0, len(data), 96):
        line = bytearray()
        for value in data[start:start + 96]:
            byte = (value + 42) & 255
            if byte in (0, 9, 10, 13, 61):
                line.extend([61, (byte + 64) & 255])
            else:
                line.append(byte)
        if line.startswith(b"."):
            article.append(46)
        article.extend(line + b"\r\n")
    article = (f"=ybegin line=128 size={len(data)} name={filename}\r\n".encode() + article +
               f"=yend size={len(data)} crc32={zlib.crc32(data):08x}\r\n.\r\n".encode())
    hits = {"body": 0, "search": 0, "nzb": 0}

    class News(socketserver.StreamRequestHandler):
        def handle(self):
            self.connection.settimeout(10)
            self.wfile.write(b"200 fixture NNTP ready\r\n")
            for line in self.rfile:
                instruction = line.partition(b" ")[0].strip().upper()
                if instruction == b"CAPABILITIES":
                    self.wfile.write(b"101 Capability list\r\nVERSION 2\r\nREADER\r\n.\r\n")
                elif instruction == b"MODE":
                    self.wfile.write(b"200 Reader mode\r\n")
                elif instruction == b"GROUP":
                    self.wfile.write(b"211 1 1 1 alt.binaries.test\r\n")
                elif instruction == b"STAT":
                    self.wfile.write(b"223 1 <fixture@local.invalid>\r\n")
                elif instruction in (b"BODY", b"ARTICLE"):
                    hits["body"] += 1
                    status = b"222 1 <fixture@local.invalid>\r\n" if instruction == b"BODY" else (
                        b"220 1 <fixture@local.invalid>\r\nMessage-ID: <fixture@local.invalid>\r\n\r\n")
                    self.wfile.write(status + article)
                elif instruction == b"QUIT":
                    self.wfile.write(b"205 closing connection\r\n")
                    return
                else:
                    self.wfile.write(b"500 Unrecognized command\r\n")

    class Catalog(BaseHTTPRequestHandler):
        def do_GET(self):
            target = urllib.parse.urlsplit(self.path)
            fields = urllib.parse.parse_qs(target.query)
            if target.path == "/fixture.nzb":
                hits["nzb"] += 1
                body = f"""<?xml version="1.0" encoding="UTF-8"?>
                    <nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
                    <file poster="Local Fixture" date="{int(datetime.now().timestamp())}" subject="&quot;{filename}&quot; yEnc (1/1)">
                    <groups><group>alt.binaries.test</group></groups>
                    <segments><segment bytes="{len(data)}" number="1">fixture@local.invalid</segment></segments>
                    </file></nzb>"""
            elif fields.get("t") == ["caps"]:
                body = """<caps><server title="Local fixture"/><limits max="50" default="50"/><searching>
                    <search available="yes" supportedParams="q"/>
                    <movie-search available="yes" supportedParams="q,imdbid"/>
                    <tv-search available="no" supportedParams="q"/></searching>
                    <categories><category id="2000" name="Movies"/></categories></caps>"""
            else:
                hits["search"] += 1
                base = f"http://127.0.0.1:{self.server.server_port}"
                download = escape(f"{base}/fixture.nzb?apikey=generated-fixture-only")
                date = format_datetime(datetime.now(timezone.utc))
                body = f"""<rss xmlns:newznab="urn:x-newznab"><channel><newznab:response offset="0" total="1"/>
                    <item><title>Fixture.Movie.2026.1080p.WEB-DL</title><link>{download}</link>
                    <pubDate>{date}</pubDate><newznab:attr name="imdb" value="0000042"/>
                    <newznab:attr name="size" value="4194304"/><newznab:attr name="category" value="2040"/>
                    </item></channel></rss>"""
            encoded = body.encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/xml")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

        def log_message(self, *_):
            pass

    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), News) as nntp, ThreadingHTTPServer(("127.0.0.1", 0), Catalog) as indexer:
        nntp.daemon_threads = True
        threading.Thread(target=nntp.serve_forever, daemon=True).start()
        threading.Thread(target=indexer.serve_forever, daemon=True).start()
        env = os.environ | {
            "NUVIO_USENET_FIXTURE_INDEXER": f"http://127.0.0.1:{indexer.server_port}",
            "NUVIO_USENET_FIXTURE_NNTP": str(nntp.server_address[1]),
            "NUVIO_USENET_FIXTURE_MEDIA": str(fixture),
            "NUVIO_USENET_FIXTURE_BINARY": str(binary),
            "XDG_CACHE_HOME": str(cache),
            "XDG_CONFIG_HOME": str(root / "config"),
        }
        try:
            subprocess.run(command, env=env, check=True, timeout=180)
            assert all(hits.values()), f"Expected real indexer, NZB, and NNTP activity: {hits}"
            print("Generated loopback Newznab, NZB, and NNTP requests verified.")
        finally:
            indexer.shutdown()
            nntp.shutdown()
