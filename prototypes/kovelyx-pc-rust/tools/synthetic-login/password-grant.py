#!/usr/bin/env python3
"""Synthetic GoTrue password-grant contract, never a real account service.

Only the documented Supabase token endpoint is implemented; downstream profile
RPC semantics are deliberately NOT guessed. All request contents stay in memory.
"""
import argparse
import dataclasses
import http.server
import json
import pathlib
import socket
import time
import unittest
import uuid

EMAIL = 'gpui-positive-fixture@example.invalid'
PASSWORD = 'fixture-only-not-a-real-password'
APIKEY = 'fake-loopback-gpui-contract-only'
ROUTE = '/auth/v1/token?grant_type=password'
ACCESS = 'fixture-only-opaque-access-not-a-real-token'
REFRESH = 'fixture-only-opaque-refresh-not-a-real-token'


def unique_pairs(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError('duplicate key')
        obj[key] = value
    return obj


@dataclasses.dataclass
class Contract:
    accepted: int = 0
    refused: int = 0
    unsupported: int = 0

    def reply(self, method, path, headers, body):
        if method != 'POST' or path != ROUTE:
            self.unsupported += 1
            return 404, {'error': 'UNSUPPORTED_FIXTURE_ROUTE'}
        try:
            if headers.get('apikey') != APIKEY:
                raise ValueError('wrong fixture client')
            if headers.get('content-type', '').lower().split(';')[0].strip() != 'application/json':
                raise ValueError('wrong content type')
            if not isinstance(body, bytes) or len(body) > 1024:
                raise ValueError('wrong body length')
            value = json.loads(body.decode('utf-8'), object_pairs_hook=unique_pairs)
            if value != {'email': EMAIL, 'password': PASSWORD}:
                raise ValueError('not the known synthetic input')
        except (ValueError, UnicodeError, RecursionError):
            self.refused += 1
            return 400, {'error': 'invalid_grant', 'error_description': 'Fixture input refused'}
        self.accepted += 1
        now = int(time.time())
        return 200, {
            'access_token': ACCESS, 'refresh_token': REFRESH, 'token_type': 'bearer',
            'expires_in': 3600, 'expires_at': now + 3600,
            'user': {'id': str(uuid.uuid4()), 'aud': 'authenticated', 'role': 'authenticated',
                     'email': EMAIL, 'is_anonymous': False, 'app_metadata': {'provider': 'email', 'providers': ['email']},
                     'user_metadata': {}, 'created_at': '2026-01-01T00:00:00Z'},
        }

    def receipt(self):
        # Never expose credentials, identifiers, path text, tokens, body or headers.
        return {'synthetic_password_grants_accepted': self.accepted,
                'synthetic_requests_refused': self.refused,
                'unsupported_routes': self.unsupported,
                'scope': 'password grant contract only; no signed-in page claim'}


def serve(port, receipt):
    # The caller must first create and verify a kernel loopback-only namespace.
    # Do not silently downgrade to a network-enabled runner or bind any other addr.
    if socket.if_nameindex() != [(1, 'lo')]:
        raise SystemExit('Refusing to bind outside loopback-only namespace.')
    contract = Contract()
    if receipt.exists() or receipt.is_symlink() or not receipt.parent.is_dir():
        raise SystemExit('Require a fresh receipt path in disposable private directory.')
    def record():
        next_path=receipt.with_suffix('.next')
        next_path.write_text(json.dumps(contract.receipt())+'\n', encoding='utf-8')
        next_path.replace(receipt)
    record()
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass  # do not log requests, paths, errors or any body
        def log_error(self, *_):
            pass
        def send_error(self, code, message=None, explain=None):
            # Parser-level errors also get fixed text; no echoed input.
            self.respond(400, {'error':'INVALID_FIXTURE_REQUEST'})
        def respond(self, code, payload):
            data=json.dumps(payload,separators=(',',':')).encode('utf-8')
            self.send_response_only(code)
            self.send_header('Content-Type','application/json')
            self.send_header('Content-Length',str(len(data)))
            self.send_header('Connection','close')
            self.end_headers()
            self.close_connection=True
            self.wfile.write(data)
        def perform(self):
            if self.path != ROUTE or self.command != 'POST':
                code,payload=contract.reply(self.command,self.path,{},b'')
            else:
                try:
                    lengths=self.headers.get_all('Content-Length',[])
                    if len(lengths)!=1 or self.headers.get('Transfer-Encoding') is not None:
                        raise ValueError
                    length=int(lengths[0]);
                    if not 0<=length<=1024: raise ValueError
                    if len(self.headers.get_all('apikey',[])) != 1 or len(self.headers.get_all('Content-Type',[])) != 1:
                        raise ValueError
                    body=self.rfile.read(length)
                    if len(body)!=length: raise ValueError
                    code,payload=contract.reply(self.command,self.path,{'apikey':self.headers.get('apikey'),'content-type':self.headers.get('Content-Type')},body)
                except (ValueError, OSError):
                    contract.refused+=1; code,payload=400,{'error':'INVALID_FIXTURE_REQUEST'}
            try:
                self.respond(code,payload)
            except OSError:
                # A disconnected requester did not receive a successful grant.
                if code==200: contract.accepted-=1; contract.refused+=1
            finally:
                record()
        do_POST=perform
        do_GET=perform
        do_PUT=perform
        do_DELETE=perform
        do_PATCH=perform
        do_OPTIONS=perform
        do_HEAD=perform
    class Server(http.server.HTTPServer):
        def get_request(self):
            conn, peer = super().get_request()
            conn.settimeout(3)
            return conn,peer
        def handle_error(self, *_):
            # Keep all parser/handler data private, even for malformed requests.
            contract.refused += 1
            record()
    with Server(('127.0.0.1', port), Handler) as server:
        server.serve_forever()


class ContractTests(unittest.TestCase):
    def setUp(self):
        self.c=Contract(); self.headers={'apikey':APIKEY,'content-type':'application/json'}
        self.body=json.dumps({'email':EMAIL,'password':PASSWORD}).encode()
    def call(self, body=None, headers=None, method='POST', path=ROUTE):
        return self.c.reply(method,path,self.headers if headers is None else headers,self.body if body is None else body)
    def test_exact_fake_positive(self):
        code,data=self.call(); self.assertEqual(code,200)
        self.assertEqual(data['access_token'],ACCESS); self.assertFalse(data['user']['is_anonymous'])
        self.assertEqual(self.c.accepted,1)
    def test_bad_password(self):
        self.assertEqual(self.call(b'{"email":"gpui-positive-fixture@example.invalid","password":"wrong"}')[0],400)
    def test_foreign_email(self):
        self.assertEqual(self.call(json.dumps({'email':'other@example.invalid','password':PASSWORD}).encode())[0],400)
    def test_wrong_apikey(self):
        self.assertEqual(self.call(headers={'apikey':'not-fixture','content-type':'application/json'})[0],400)
    def test_duplicate_field(self):
        self.assertEqual(self.call(b'{"email":"a","email":"b","password":"x"}')[0],400)
    def test_oversize_or_bad_encoding(self):
        for body in (b'x'*1025,b'\xff'):
            self.assertEqual(self.call(body)[0],400)
    def test_wrong_grant_and_method(self):
        for method,path in [('POST','/auth/v1/token?grant_type=refresh_token'),('GET',ROUTE)]:
            self.assertEqual(self.call(method=method,path=path)[0],404)
    def test_undocumented_profile_rpc_not_faked(self):
        self.assertEqual(self.call(path='/rest/v1/rpc/unknown')[0],404)
        self.assertEqual(self.c.unsupported,1)
    def test_receipt_contains_no_data(self):
        self.call(); safe=json.dumps(self.c.receipt())
        for value in (EMAIL,PASSWORD,APIKEY,ACCESS,REFRESH,ROUTE): self.assertNotIn(value,safe)

if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--selftest',action='store_true'); ap.add_argument('--port',type=int); ap.add_argument('--receipt',type=pathlib.Path)
    args=ap.parse_args()
    if args.selftest:
        unittest.main(argv=['synthetic-contract'],verbosity=1)
    elif args.port and 1024<=args.port<=65535 and args.receipt:
        serve(args.port,args.receipt)
    else:
        ap.error('Use --selftest or explicit loopback port and fresh private receipt path.')
