# Installer et mettre à jour Kovelyx

Choisissez **un seul installateur** sur le [site Kovelyx](https://anderson76389.github.io/Kovelyx/#plateformes) ou dans la [dernière publication GitHub](https://github.com/anderson76389/Kovelyx/releases/latest). Dans les noms ci-dessous, `X.Y.Z` représente le numéro de version.

| Appareil | Fichier à ouvrir |
| --- | --- |
| [Windows 10 ou 11 x64](https://anderson76389.github.io/Kovelyx/?plateforme=desktop#plateformes) | `Kovelyx-Windows-Setup-vX.Y.Z.exe` |
| [Linux x86_64](https://anderson76389.github.io/Kovelyx/?plateforme=linux#plateformes) | `Kovelyx-Linux-x86_64-vX.Y.Z.AppImage` |
| [Téléphone ou tablette Android](https://anderson76389.github.io/Kovelyx/?plateforme=android#plateformes) | `Kovelyx-Android-vX.Y.Z.apk` |
| [Android TV ou Google TV](https://anderson76389.github.io/Kovelyx/?plateforme=tv#plateformes) | `Kovelyx-TV-vX.Y.Z-universal.apk` |

GitHub affiche aussi quatre petits fichiers `.sha256`. Les anciennes versions de Kovelyx les utilisent pour vérifier les téléchargements. Pour installer l’application, ouvrez uniquement le fichier de votre appareil. GitHub ajoute ses propres liens vers les archives du code source.

## Mettre à jour sans perdre ses données

- **Android et Android TV** — sauvegardez vos données et installez l’APK de la même plateforme par-dessus la version existante. En cas de conflit de signature, gardez l’installation et vérifiez sa provenance avant toute désinstallation.
- **Android TV** — la bannière propose une version plus récente compatible lorsque les notifications de mise à jour sont activées. Elle disparaît après la mise à niveau. Si GitHub est temporairement inaccessible, réessayez plus tard.
- **Windows et Linux** — conservez le format de votre installation. Consultez le [guide PC](PC.md) ou le [guide Linux](LINUX.md) avant de changer de format. Les variantes MSI, ZIP portable, DEB et RPM peuvent être disponibles dans les archives temporaires des compilations.

## Compatibilité et conservation

La [v1.1.1167](https://github.com/anderson76389/Kovelyx/releases/tag/v1.1.1167) reste disponible pour les anciennes installations. La `tv-v1.1.1405` est un relais permanent pour les TV restées en 1.1.1378 ou avant : elles ne voient que les tags `tv-v…`. La v1.1.1168 utilisait des archives ZIP. Depuis la v1.1.1169, les quatre installateurs sont directement téléchargeables avec leurs empreintes.

La [publication automatique](../scripts/publish-verified-preview.py) vérifie la provenance des quatre applications, les signatures Android et les empreintes des fichiers. Le [nettoyage](../scripts/prune-releases.py) conserve les quatre premières publications et les quatre plus récentes, ainsi que la version de transition et le coffre de dépendances natives. Les tags Git sont conservés.

## Notes de version

Le bouton d’information de la bannière affiche le texte de la version publiée. Ce texte contient seulement les nouveautés depuis la version précédente. Il reprend la liste placée sous une ligne « Nouveautés : » dans le message du commit fusionné, sinon le titre de ce commit. Les changements limités aux guides, aux tests ou à GitHub Actions n’y figurent pas.

## Maintenance du site et des versions

Le [site de téléchargement](./index.html) recherche les fichiers publiés sur GitHub. Une compilation réussie peut encore être en attente de publication. Les archives de test de GitHub Actions ont une date d’expiration.

Les changements dans `docs/` sont [synchronisés vers GitHub Pages](../.github/workflows/pages.yml). Le [test du site](../.github/workflows/site-check.yml) vérifie les ressources, les liens locaux et la sélection des téléchargements. Une erreur 403 lors de la publication nécessite de vérifier les droits du workflow. Gardez les jetons d’accès dans les secrets GitHub.

Voir aussi les [contrôles sur appareils](RECETTE_STABILISATION.md).
