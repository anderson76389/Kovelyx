# Kovelyx — téléchargements et publication GitHub

## Choisir le bon fichier

Le [site de téléchargement](https://anderson76389.github.io/Kovelyx/#plateformes) propose les quatre applications de la [publication GitHub](https://github.com/anderson76389/Kovelyx/releases/latest). Choisir le fichier qui correspond à l’appareil.

| Appareil | Fichier à ouvrir |
| --- | --- |
| Windows 10 ou 11 en 64 bits | Installateur Windows Setup au format EXE |
| Linux x86_64 | AppImage Linux |
| Téléphone ou tablette Android | APK Android mobile |
| Téléviseur ou box Android TV | APK TV universel |

Les fichiers `.sha256` servent au contrôle d’intégrité. Le téléchargement direct ne nécessite aucune extraction. Les archives de test GitHub Actions peuvent contenir d’autres formats.

## Mise à jour Android

La [publication v1.1.1369](https://github.com/anderson76389/Kovelyx/actions/runs/50536094554) a comparé les certificats des deux APK à ceux de la v1.1.1368. Ils correspondent. Sauvegarder ses données, puis installer la mise à jour de la même plateforme par-dessus la version existante. En cas de conflit de signature avec une ancienne préversion, conserver l’installation et vérifier sa provenance avant toute désinstallation.

Voir le [bilan des tests et les essais à effectuer sur appareils](./RECETTE_STABILISATION.md).

## Historique du 16 octobre 2026

Les références qui suivent concernent d’anciennes préversions. Certains fichiers historiques ont depuis été retirés. Utiliser les liens en haut de page pour les téléchargements actuels.

| Plateforme | Fichier | Contrôle effectué | Téléchargement |
|---|---|---|---|
| Windows x64 | `Kovelyx-Windows-Setup-v0.1.377-alpha.exe` | EXE, MSI et ZIP portable publiés ; lancement de la version portable avec les DNS Nuvio bloqués sur runner Windows réussi. Ne démontre pas la lecture de toutes les sources. | [Release Windows](https://github.com/anderson76389/Kovelyx/releases/tag/v0.1.377-alpha) |
| Android mobile 7+ | `Kovelyx-Android-android-preview-d863d3012c93.apk` | APK publiée, compilation autonome réussie, puis installation, démarrage et navigation sur émulateur avec DNS Nuvio bloqué validés ; pas encore de test multimédia complet. | [APK Android](https://github.com/anderson76389/Kovelyx/releases/tag/android-preview-d863d3012c93) |
| Android TV / Google TV 7+ | `Kovelyx-TV-tv-preview-58bf54ff901a-universal.apk` | APK universelle publiée, installée et lancée sur émulateur TV, navigation télécommande sous filtrage DNS Nuvio réussie. | [APK Android TV](https://github.com/anderson76389/Kovelyx/releases/tag/tv-preview-58bf54ff901a) |

**Preuve runtime mobile et TV :** [exécution GitHub Actions](https://github.com/anderson76389/Kovelyx/actions/runs/38922387126). **Preuve Windows :** [démarrage réel sous blocage Nuvio](https://github.com/anderson76389/Kovelyx/actions/runs/38918493653). Les tests sont limités à ces versions et scénarios, pas à toutes les fonctions multimédias.

Les APK de cet essai étaient **des préversions Debug** : ils doivent encore être testés avec des sources, des profils et des appareils réels. **Ne pas installer la version Android mobile sur une TV Box à la place de la version TV.** Les deux utilisent des interfaces et des identifiants différents.

### Différence entre Releases et Artifacts

- **GitHub Releases :** fichiers directement téléchargeables, sans ZIP imposé par GitHub Actions ; recommandés pour la distribution.
- **GitHub Actions / Artifacts :** archive ZIP contenant l'APK à décompresser, accès parfois réservé aux comptes GitHub ; date d’expiration propre à chaque artefact.
- Une compilation réussie n'est pas une validation complète des lecteurs, identifiants, services tiers ou appareils réels.

## Erreur de publication Android 403 — historique résolu

Les anciens workflows ont rencontré des erreurs HTTP 403 lors de la création de Releases. **Ce blocage n’est plus général : les préversions Android mobile et TV figurent bien dans Releases.** Les journaux anciens restent disponibles à titre de diagnostic, mais il n’est pas nécessaire de configurer une nouvelle clé d’accès simplement pour télécharger les versions actuellement publiées.

Si une **nouvelle** publication échoue avec une erreur 403, vérifier les droits `Settings → Actions → General → Workflow permissions` et, uniquement si nécessaire, configurer un jeton GitHub aux permissions minimales dans le secret `KOVELYX_RELEASE_TOKEN`. Ne jamais publier ce secret dans le dépôt ou le chat.

Un échec peut aussi indiquer qu’aucun APK de la plateforme visée n’a été compilé lors du commit : les workflows ont été ajustés pour distinguer ce cas d’un échec réel de l’application.

## Historique du refus de publication Windows

Un build Windows peut réussir sa compilation et ses vérifications SHA-256, puis recevoir **HTTP 403 `Resource not accessible by integration`** pendant `gh release create`. Exemple vérifié : [38921809378](https://github.com/anderson76389/Kovelyx/actions/runs/38921809378). Cela concerne la permission de création de Releases, pas un plantage de l'EXE.

La publication Windows de la v1.1.1369 a réussi. Le diagnostic historique ci-dessus s’applique uniquement si une nouvelle erreur similaire apparaît.

## État de l'indépendance

Le dépôt, les builds, l'identité et les sources sont chez Kovelyx ; l'audit des dépendances héritées de Nuvio est encore en cours. Les notices de licences et attributions doivent être conservées.
