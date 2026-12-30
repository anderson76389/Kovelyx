import unittest
from sigpolicy import Policy, PolicyError, resolve, validate, collect

def good(global_text="Required DatabaseOptional", **repos):
    return validate(global_text,{"msys":"","ucrt64":"",**repos})

class PolicyTests(unittest.TestCase):
    def test_blank_repository_inherits_required_trusted_only(self):
        r=good(clangarm64="")
        self.assertEqual(r["repositories"]["clangarm64"],r["global"])
        self.assertEqual(r["global"]["package_check"],"Required")
        self.assertEqual(r["global"]["package_trust"],"TrustedOnly")
    def test_database_optional_overlay(self):
        r=good("Required TrustedOnly",clang64="DatabaseOptional")
        self.assertEqual(r["repositories"]["clang64"]["database_check"],"Optional")
        self.assertEqual(r["repositories"]["clang64"]["package_check"],"Required")
    def test_normalized_linewise_output(self):
        r=good("PackageRequired\nPackageTrustedOnly\nDatabaseOptional\nDatabaseTrustedOnly\n",clangarm64="\r\n")
        self.assertEqual(r["repositories"]["clangarm64"],r["global"])
    def test_required_checked_with_documented_default_trust(self):
        self.assertEqual(good("PackageRequired DatabaseOptional")["global"]["package_trust"],"TrustedOnly")
    def test_sequential_overlay(self):
        p=resolve("Required DatabaseOptional PackageTrustAll PackageTrustedOnly",Policy())
        self.assertEqual(p,Policy(database_check="Optional"))
    def test_global_weak_even_if_repos_override(self):
        for weakness in ("","Optional","Never","Required TrustAll","PackageOptional","PackageNever",
                         "Required PackageTrustAll","Required DatabaseTrustAll","DatabaseNever",
                         "Required unknown"):
            with self.subTest(weakness=weakness), self.assertRaises(PolicyError):
                validate(weakness,{"msys":"Required TrustedOnly","ucrt64":"Required TrustedOnly"})
    def test_repository_weak(self):
        for weakness in ("Optional","Never","TrustAll","PackageOptional","PackageNever",
                         "PackageTrustAll","PackageRequired PackageOptional","TrustedOnly TrustAll",
                         "DatabaseTrustAll","DatabaseNever","unknown"):
            with self.subTest(weakness=weakness), self.assertRaises(PolicyError):
                good(clangarm64=weakness)
    def test_unknown_or_missing_repository(self):
        for repos in ({"msys":""},{"ucrt64":""},{"msys":"","ucrt64":"","unknown":""}):
            with self.assertRaises(PolicyError):validate("Required",repos)
    def test_exact_pacman_conf_commands(self):
        replies={("SigLevel",):"Required DatabaseOptional",("--repo-list",):"msys\nucrt64\nclangarm64\n",
                 ("--repo","msys","SigLevel"):"",("--repo","ucrt64","SigLevel"):"DatabaseOptional",
                 ("--repo","clangarm64","SigLevel"):""}
        self.assertEqual(collect(lambda *args:replies[args])["repositories"]["clangarm64"]["package_check"],"Required")
    def test_duplicate_repo_query(self):
        with self.assertRaises(PolicyError):
            collect(lambda *args: "Required" if args==("SigLevel",) else "msys ucrt64 msys")

if __name__=="__main__":unittest.main()
