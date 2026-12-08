#!/usr/bin/env python3
"""Static guard of the app entry points, complementary to real backend tests."""
from pathlib import Path
import unittest

ROOT=Path(__file__).resolve().parents[2]

class AccountGateTest(unittest.TestCase):
    def test_mobile_and_desktop_cannot_restore_or_create_a_guest_session(self):
        for app in ("desktop","mobile"):
            with self.subTest(app=app):
                root=ROOT/f"apps/{app}/composeApp/src/commonMain/kotlin/com/kovelyx/app"
                repository=(root/"core/auth/AuthRepository.kt").read_text()
                screen=(root/"features/auth/AuthScreen.kt").read_text()
                gate=(root/"AppGate.kt").read_text()
                self.assertNotIn("AuthStorage.loadAnonymousUserId()",repository)
                self.assertNotIn("AuthStorage.saveAnonymousUserId(",repository)
                self.assertNotIn("isAnonymous = true",repository)
                self.assertIn("AuthStorage.clearAnonymousUserId()",repository)
                self.assertNotIn("signInAnonymously(",screen)
                self.assertNotIn("signUpWithEmail(",screen)
                self.assertNotIn("onContinueWithoutAccount",screen)
                self.assertIn("CloudflareAccountClient.enabled",screen)
                self.assertIn("authenticatedState.isAnonymous",gate)
                self.assertIn("CloudflareAccountClient.currentSession?.userId != authenticatedState.userId",gate)
    def test_updates_are_available_before_authentication(self):
        for app in ("desktop", "mobile"):
            with self.subTest(app=app):
                gate=(ROOT/f"apps/{app}/composeApp/src/commonMain/kotlin/com/kovelyx/app/AppGate.kt").read_text()
                signed_out=gate.split("AppGateScreen.Auth.name -> {",1)[1].split("AppGateScreen.ProfileSelection.name -> {",1)[0]
                self.assertIn("rememberAppUpdaterController()",signed_out)
                self.assertIn("AppUpdaterHost(controller = updater",signed_out)
                self.assertLess(signed_out.index("AppUpdaterHost("),signed_out.index("AuthScreen("))
        activity=(ROOT/"apps/tv/app/src/main/java/com/kovelyx/tv/MainActivity.kt").read_text()
        signed_out=activity.split("} else if (authState !is AuthState.FullAccount) {",1)[1].split("val shouldShowProfileSelection",1)[0]
        self.assertIn("UpdateBannerHost(",signed_out)
        self.assertIn("signedOutUpdater::installUpdateOrRequestPermission",signed_out)
        self.assertLess(signed_out.index("UpdateBannerHost("),signed_out.index("AuthQrSignInScreen("))

    def test_tv_signed_out_path_does_not_depend_on_first_launch(self):
        root=ROOT/"apps/tv/app/src/main/java/com/kovelyx/tv"
        activity=(root/"MainActivity.kt").read_text()
        login=(root/"ui/screens/account/AuthQrSignInScreen.kt").read_text()
        self.assertIn("} else if (authState !is AuthState.FullAccount) {",activity)
        self.assertIn("if (authManager.authState.value !is AuthState.FullAccount) return@launch",activity)
        self.assertNotIn("R.string.auth_qr_continue_without_account",login)
        self.assertIn("if (onContinue != null && !isSignedIn) return",login)

if __name__=="__main__":
    unittest.main()
