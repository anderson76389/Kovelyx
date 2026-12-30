import unittest
from parse_results import discover, verify, verify_single

def listing(n=86):
    return "".join(f"a::real_desktop_{i}: test\n" for i in range(n)) + f"\n{n} tests, 0 benchmarks\n"

def output(names, statuses=None):
    statuses = statuses or ["ok"] * len(names)
    p, f, i = (statuses.count(s) for s in ("ok", "FAILED", "ignored"))
    flag = "FAILED" if f else "ok"
    return (f"running {len(names)} tests\n"
            + "".join(f"test {n} ... {s}\n" for n,s in zip(names,statuses))
            + f"test result: {flag}. {p} passed; {f} failed; {i} ignored; 0 measured; 100 filtered out; finished in 40.1s\n")

class ParserTests(unittest.TestCase):
    def setUp(self):
        self.names = discover(listing())
        self.ok = output(self.names)
    def test_exact(self):
        self.assertTrue(verify(self.names, self.ok, 0)["passed"])
    def test_minimum_and_duplicate_listing(self):
        self.assertEqual(len(discover(listing(71))), 71)
        for x in (listing(70), listing().replace("a::real_desktop_1: test", "a::real_desktop_0: test")):
            with self.assertRaises(ValueError): discover(x)
    def test_truncation(self):
        for x in ("\n".join(self.ok.splitlines()[:-1]), self.ok.splitlines()[0]):
            with self.assertRaises(ValueError): verify(self.names, x, 0)
    def test_missing_and_duplicate(self):
        line=f"test {self.names[0]} ... ok\n"
        for x in (self.ok.replace(line,""), self.ok.replace(line,line*2)):
            with self.assertRaises(ValueError): verify(self.names,x,0)
    def test_mixed_failure(self):
        r=verify(self.names, output(self.names, ["ok"]*84+["FAILED","ignored"]),101)
        self.assertFalse(r["passed"]); self.assertEqual((r["passed_count"],r["failed_count"],r["ignored_count"]),(84,1,1))
    def test_wrong_exit(self):
        self.assertFalse(verify(self.names,self.ok,101)["passed"])
    def test_malformed_summary_and_unexpected(self):
        for x in (self.ok.replace("86 passed","85 passed"), self.ok.replace(self.names[0],"unknown::real_desktop_999")):
            with self.assertRaises(ValueError): verify(self.names,x,0)
    def test_no_raw_log_egress(self):
        r=verify(self.names, self.ok+"synthetic arbitrary message never copied\n",0)
        self.assertNotIn("synthetic",str(r))


    def test_interleaved_result_remains_unresolved(self):
        line=f"test {self.names[0]} ... ok"
        with self.assertRaisesRegex(ValueError,"malformed-result"):
            verify(self.names,self.ok.replace(line,line.replace(" ... ok"," ... native noise\nok")),0)
    def test_single_success_and_fixed_identifier(self):
        name=self.names[0]
        text="running 1 test\n.\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 85 filtered out; finished in 0.1s\n"
        self.assertTrue(verify_single(name,text,0)["passed"])
        self.assertFalse(verify_single(name,text,101)["passed"])
        with self.assertRaises(ValueError): verify_single("out_of_scope",text,0)
    def test_single_missing_duplicate_malformed_false_pass(self):
        text="running 1 test\n.\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 85 filtered out; finished in 0.1s\n"
        for bad in (text.replace("running 1 test","running 2 tests"),
                    text+text.splitlines()[-1]+"\n",
                    text.replace("1 passed","2 passed"),
                    text.replace(".\n","..\n"),text.replace("0 ignored","1 ignored"),
                    text.split("test result:")[0]):
            with self.assertRaises(ValueError):verify_single(self.names[0],bad,0)
        self.assertFalse(verify_single(self.names[0],text.replace(".\n","native log without marker\n"),0)["passed"])
        self.assertFalse(verify_single(self.names[0],text.replace(".\n",".\n.\n"),0)["passed"])
    def test_single_failure_not_masked_by_noise(self):
        txt="running 1 test\nF\nsynthetic secret diagnostic never copied\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 100 filtered out; finished in 0.3s\n"
        r=verify_single(self.names[0],txt,101)
        self.assertFalse(r["passed"]); self.assertNotIn("synthetic",str(r))

if __name__=="__main__":
    unittest.main()
