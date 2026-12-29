#!/usr/bin/env bash
# Compiler les applications mobile, TV et Linux. Usage : offline-all-builds.sh SOURCES online|offline
# En mode offline, Gradle n'utilise que les bibliothèques de l'archive restaurée.
set -euo pipefail
source_root="$1"
mode="$2"
: "${GRADLE_USER_HOME:?}" "${VAULT_JVM:?}" "${VAULT_JDKS:?}"
# Les mêmes dépôts Gradle doivent être déclarés avant et après la restauration.
test "${GITHUB_ACTIONS:-}" = true

common=(-I "$source_root/scripts/tests/offline-maven-mirror.init.gradle"
  --no-daemon --max-workers=2 --no-build-cache --no-configuration-cache
  -Pkotlin.compiler.execution.strategy=in-process "-Dorg.gradle.jvmargs=$VAULT_JVM" "$VAULT_JDKS")
if [ "$mode" = offline ]; then
  test -z "$(ip route show default)"
  common+=(--offline --rerun-tasks)
fi

run() {
  local project="$1"; shift
  echo "::group::$project ($mode)"
  (cd "$source_root/apps/$project" && chmod +x gradlew && ./gradlew "$@" "${common[@]}")
  echo "::endgroup::"
}

run tv :app:assembleFullDebug :app:testFullDebugUnitTest --tests 'com.kovelyx.tv.core.deeplink.DeepLinkParserTest' \
  -Pkovelyx.optimizedDistribution=true
run mobile :androidApp:assembleFullDebug :composeApp:testAndroidHostTest \
  -Pnuvio.android.distribution=full -Pkovelyx.optimizedDistribution=true
(
  cd "$source_root/apps/desktop"
  chmod +x gradlew
  xvfb-run -a -s '-screen 0 1920x1080x24' ./gradlew :composeApp:desktopTest :composeApp:packageReleaseDeb "${common[@]}"
)
