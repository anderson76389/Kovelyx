#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
import io
import json

spec=importlib.util.spec_from_file_location("private_owner",Path(__file__).parents[1]/"scripts/deploy-private-account.py")
module=importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class PrivateOwnerTest(unittest.TestCase):
    def test_public_readiness_identifies_itself_without_credentials(self):
        healthy = dict(service="Kovelyx Cloud", status="ok", ownerOnly=True,
                       registrationOpen=False, tmdbLockSchema=1)
        for changes in ({}, {"registrationOpen": True}, {"tmdbLockSchema": None},
                        {"ownerOnly": False}, {"status": "not_ready"}):
            with patch.object(module, "urlopen", return_value=io.BytesIO(
                    json.dumps({**healthy, **changes}).encode())) as fetch:
                self.assertEqual(module.owner_ready("https://example.org/ready"), not changes)
                request = fetch.call_args.args[0]
                self.assertEqual(request.get_header("User-agent"), "Kovelyx-private-owner")
                self.assertIsNone(request.get_header("Authorization"))
                self.assertIsNone(request.data)

    def test_existing_unique_owner(self):
        self.assertEqual(module.select_owner([{"id":"owner"}]),"owner")
    def test_ambiguous_or_empty_database_is_never_guessed(self):
        for rows in ([],[{"id":"owner"},{"id":"other"}]):
            with self.assertRaises(RuntimeError):
                module.select_owner(rows)
    def test_explicit_and_previously_pinned_owner(self):
        rows=[{"id":"owner"},{"id":"other"}]
        self.assertEqual(module.select_owner(rows,"owner"),"owner")
        self.assertEqual(module.select_owner(rows,previous="owner"),"owner")
        with self.assertRaises(RuntimeError):
            module.select_owner(rows,"other","owner")
        with self.assertRaises(RuntimeError):
            module.select_owner(rows,"absent")
    def test_invalid_identity_is_rejected(self):
        with self.assertRaises(RuntimeError):
            module.select_owner([{"id":"invalid id"}])

if __name__=="__main__":
    unittest.main()
