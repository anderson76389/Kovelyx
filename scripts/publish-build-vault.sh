#!/usr/bin/env bash
# Publier l'archive des bibliothèques dans une Release durable, jamais remplacée.
# Usage : publish-build-vault.sh linux|windows DOSSIER_DE_L_ARCHIVE
set -euo pipefail
system="$1"
vault="$2"
: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}" "${GITHUB_RUN_NUMBER:?}"
tag="build-vault-v$GITHUB_RUN_NUMBER"
parts="$(mktemp -d)"
# GitHub refuse les fichiers de 2 Gio ou plus.
split --bytes=1900M --numeric-suffixes=1 --suffix-length=2 \
  "$vault/dependencies.tar.gz" "$parts/Kovelyx-bibliotheques-$system.tar.gz.partie"
cp "$vault/dependencies.sha256" "$parts/Kovelyx-bibliotheques-$system.sha256"

notes="Archive de récupération : les bibliothèques et outils téléchargés pour compiler Kovelyx, avec leurs licences d'origine.
Elle ne contient ni clé, ni mot de passe, ni compte. Ce n'est pas une version de l'application.
Restauration : docs/COFFRE_COMPILATION.md. Sources : $GITHUB_SHA"
# Les deux systèmes publient dans la même Release ; le premier la crée.
if ! gh release view "$tag" --repo "$GITHUB_REPOSITORY" >/dev/null 2>&1; then
  gh release create "$tag" --repo "$GITHUB_REPOSITORY" --target "$GITHUB_SHA" --prerelease --latest=false \
    --title "Archive des bibliothèques de compilation" --notes "$notes" \
    || gh release view "$tag" --repo "$GITHUB_REPOSITORY" >/dev/null
fi
gh release upload "$tag" "$parts"/* --repo "$GITHUB_REPOSITORY"
echo "Archive $system publiée : $tag" >> "${GITHUB_STEP_SUMMARY:-/dev/stdout}"
