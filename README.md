<div align="center">

[**Télécharger la dernière version — Windows · Linux · Android · Android TV**](https://github.com/anderson76389/Kovelyx/releases/latest)

Les profils TV reçoivent les noms, photos et fonds du compte ; leur modification se fait sur Android mobile ou PC.

<img src="./assets/brand/kovelyx-banner.svg" alt="Kovelyx : votre univers multimédia sur Windows, Linux, Android et Android TV" width="100%">

<br>

### Votre univers multimédia. Vos écrans. Vos choix.

**Kovelyx** réunit découverte, bibliothèque, lecture et personnalisation dans quatre versions conçues pour **Windows, Linux, Android et Android TV**.

[![Site officiel](https://img.shields.io/badge/SITE_OFFICIEL-DÉCOUVRIR-8656F4?style=for-the-badge&logo=googlechrome&logoColor=white)](https://anderson76389.github.io/Kovelyx/)
[![Téléchargements](https://img.shields.io/badge/RELEASES-TÉLÉCHARGER-B784FF?style=for-the-badge&logo=github&logoColor=white)](https://github.com/anderson76389/Kovelyx/releases)

[![Licence](https://img.shields.io/badge/LICENCE-GPLv3-33304A?style=for-the-badge)](./docs/PROVENANCE.md)

<sub>Projet open source • Releases multiplateformes • Sources et builds hébergés dans ce dépôt</sub>

</div>

---

## ✦ Quatre plateformes. Un seul univers.

<div align="center">

<table align="center" width="100%">
  <thead>
    <tr>
      <th align="center" colspan="4">
        <img src="./assets/brand/kovelyx-platforms.svg" alt="Illustration conceptuelle des quatre plateformes Kovelyx : Windows, Linux, Android et Android TV" width="100%">
        <p><sub>Illustration conceptuelle, non issue d'une application installée.</sub></p>
      </th>
    </tr>
    <tr>
      <th align="center" width="25%">🖥️ Windows</th>
      <th align="center" width="25%">🐧 Linux</th>
      <th align="center" width="25%">📱 Android mobile</th>
      <th align="center" width="25%">📺 Android TV</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td align="center">Windows 10/11 · x64</td>
      <td align="center">Linux x86_64 · distributions compatibles</td>
      <td align="center">Téléphones et tablettes · Android 7+</td>
      <td align="center">TV et TV Box · Android 7+</td>
    </tr>
    <tr>
      <td align="center">EXE direct · sans ZIP</td>
      <td align="center">AppImage x86_64</td>
      <td align="center">APK universel</td>
      <td align="center">APK TV · télécommande</td>
    </tr>
    <tr>
      <td align="center"><a href="https://anderson76389.github.io/Kovelyx/?plateforme=desktop#plateformes"><strong>Télécharger Windows</strong></a></td>
      <td align="center"><a href="https://anderson76389.github.io/Kovelyx/?plateforme=linux#plateformes"><strong>Télécharger Linux</strong></a></td>
      <td align="center"><a href="https://anderson76389.github.io/Kovelyx/?plateforme=android#plateformes"><strong>Télécharger Android</strong></a></td>
      <td align="center"><a href="https://anderson76389.github.io/Kovelyx/?plateforme=tv#plateformes"><strong>Télécharger Android TV</strong></a></td>
    </tr>
  </tbody>
</table>

**🐧 Linux :** même interface de bureau que Windows. Depuis v1.1.1169, téléchargez **directement l’AppImage** sur le [site Kovelyx](https://anderson76389.github.io/Kovelyx/?plateforme=linux#plateformes), sans extraire de ZIP. Les paquets DEB et RPM sont testés en compilation. La publication courante propose l’AppImage. Compatible **Intel/AMD x86_64**, avec certaines bibliothèques système ; ARM64 et les distributions non testées ne sont pas encore certifiés. [Guide d'installation Linux](./docs/LINUX.md).

</div>

<div align="center">

**Un fichier à installer par appareil.** Les quatre fichiers `.sha256` servent à vérifier les mises à jour. [Choisir le bon installateur](./docs/RELEASES.md).

**[🌐 Accéder au site des applications](https://anderson76389.github.io/Kovelyx/) · [📦 Voir toutes les Releases](https://github.com/anderson76389/Kovelyx/releases)**

</div>

> **Important :** les Releases unifiées font l'objet de contrôles automatiques de compilation, d'identité, de signature et d'empreintes SHA-256. Cela ne garantit pas l'absence de bugs sur les appareils physiques. **Mettez à jour par-dessus la version installée sans désinstaller** ; conservez une sauvegarde des données avant tout changement important. Voir le [dossier de finalisation et de maintenance](./docs/FINALISATION.md).

---

## ✨ Une expérience qui vous ressemble

<table>
<tr>
<td width="50%" valign="top"><h3>🎬 Explorer et retrouver</h3><p>Parcourir des catalogues, chercher des films et séries et organiser sa bibliothèque autour de ses sources et extensions compatibles.</p></td>
<td width="50%" valign="top"><h3>▶️ Lire à sa façon</h3><p>Lecteur intégré, sélection de sources, gestion des pistes audio et sous-titres, reprise de lecture et réglages selon la plateforme.</p></td>
</tr>
<tr>
<td valign="top"><h3>🎨 Une interface personnelle</h3><p>Le fond par défaut reprend les couleurs de votre avatar ou de votre GIF. Vous pouvez aussi choisir votre propre arrière-plan.</p></td>
<td valign="top"><h3>🧩 Des connexions modulaires</h3><p>Extensions, catalogues, Trakt, MDBList et services tiers configurables selon les fonctionnalités disponibles et les identifiants requis.</p></td>
</tr>
</table>

**Aucun catalogue de contenu protégé ni flux vidéo n'est fourni avec Kovelyx.** Les disponibilités dépendent des sources et fournisseurs configurés par l'utilisateur, ainsi que des droits applicables.

## ☁️ Profils et synchronisation

Retrouvez votre bibliothèque, votre historique et votre progression sur les quatre plateformes avec le même compte et le même profil. Les photos et les fonds modifiés sur mobile ou ordinateur se synchronisent sur la TV.

- [Compte, profils et synchronisation](./docs/COMPTE_UNIQUE.md)
- [Catalogues et Ma Collection](./docs/CATALOGUE_SYNC.md) · [Extensions](./docs/ADDON_SYNC.md)
- [Service de comptes](./services/kovelyx-cloudflare/README.md) · [Contrôles de disponibilité](./.github/workflows/cloudflare-readiness.yml) · [Portabilité](./docs/PORTABILITE_BACKEND.md)

## 🛠️ Code, tests et état technique

Le projet rassemble les sources de ses quatre versions, l'infrastructure de compte et les outils de compilation dans **un seul dépôt**.

| Répertoire | Contenu |
|:---|:---|
| [apps/desktop](./apps/desktop/) | Application PC commune Windows / Linux avec Kotlin Compose |
| [apps/mobile](./apps/mobile/) | Application Android mobile |
| [apps/tv](./apps/tv/) | Application Android TV et TV Box |
| [services/kovelyx-cloudflare](./services/kovelyx-cloudflare/) | Worker de comptes, base D1 et synchronisation |
| [vendor/engine](./vendor/engine/) | Sources du moteur conservées dans le dépôt |
| [assets/brand](./assets/brand/) | Logo, bannière et visuels de présentation |
| [docs](./docs/README.md) | Sommaire des guides, tests et procédures de maintenance |
| [shared](./shared/) | Composants communs aux applications |
| [scripts](./scripts/) | Compilation, vérifications et publication |

**Contrôles automatiques**

[![Build Windows](https://github.com/anderson76389/Kovelyx/actions/workflows/windows.yml/badge.svg)](https://github.com/anderson76389/Kovelyx/actions/workflows/windows.yml)
[![Build Linux](https://github.com/anderson76389/Kovelyx/actions/workflows/linux.yml/badge.svg)](https://github.com/anderson76389/Kovelyx/actions/workflows/linux.yml)
[![Builds APK](https://github.com/anderson76389/Kovelyx/actions/workflows/build.yml/badge.svg)](https://github.com/anderson76389/Kovelyx/actions/workflows/build.yml)
[![Cloudflare](https://github.com/anderson76389/Kovelyx/actions/workflows/cloudflare-check.yml/badge.svg)](https://github.com/anderson76389/Kovelyx/actions/workflows/cloudflare-check.yml)
[![Tests fonctionnels](https://github.com/anderson76389/Kovelyx/actions/workflows/functional-verification.yml/badge.svg)](https://github.com/anderson76389/Kovelyx/actions/workflows/functional-verification.yml)

Le code peut être compilé avec les anciens domaines Nuvio bloqués dans les scénarios testés. En revanche, **une compilation réussie ne prouve pas que chaque bouton, addon, lecteur ou connexion externe fonctionne en situation réelle**. Les tests Kotlin Android/TV et plusieurs scénarios d'émulateur récents ont réussi ; ils ne remplacent pas la validation du lecteur, des sources et de la télécommande sur appareils physiques.

**[Dossier de finalisation](./docs/FINALISATION.md) · [Audit d'indépendance](./docs/CONTROLES_INDEPENDANCE.md) · [État technique historique](./docs/ETAT_TECHNIQUE.md) · [Tests manuels PC](./docs/TESTS_PC.md) · [Suivi GitHub Actions](https://github.com/anderson76389/Kovelyx/actions)**

## 🧭 Feuille de route

- [x] Applications Windows / Android / TV regroupées dans le même dépôt ; version Linux issue de la même base Compose Desktop.
- [x] Identité Kovelyx, site de téléchargement et premières Releases par plateforme.
- [x] Compilations et premiers tests de lancement avec anciens domaines Nuvio bloqués.
- [x] Premier backend de comptes Cloudflare, avec tests d'authentification et de base D1.
- [ ] Finaliser et tester les connexions persistantes sur les quatre plateformes.
- [ ] Achever la synchronisation des profils, bibliothèques, historiques et préférences, y compris la TV.
- [ ] Valider partout les photos, GIF animés et vidéos des profils ; activer R2 uniquement si souhaité.
- [ ] Confirmer sur appareils physiques Android TV le lecteur, les sources, l'audio, les sous-titres et les mises à jour malgré les tests automatisés réussis.
- [x] Vérifier la continuité des certificats Android mobile et TV avant chaque publication.
- [ ] Confirmer la conservation des données après mise à jour sur téléphone et téléviseur physiques.
- [ ] Finaliser les audits de reproductibilité des composants natifs et d'indépendance réseau.

## 🔐 Indépendance, confidentialité et licences

**L'objectif est de ne dépendre d'aucun service Nuvio pour exploiter Kovelyx.** Les sources, distributions et premières infrastructures sont hébergées sous Kovelyx. L'indépendance intégrale du fonctionnement reste à certifier : des modules historiques, protocoles compatibles et composants natifs subsistent encore. Les API tierces telles que TMDB, Trakt, MDBList, les extensions ou les fournisseurs de lecture restent des dépendances distinctes.

Kovelyx dérive de logiciels sous **GNU GPLv3**. Les notices, crédits d'auteurs et obligations de licences sont conservés conformément aux licences applicables ; les supprimer ne renforcerait pas l'indépendance technique.

[**Provenance et licences**](./docs/PROVENANCE.md) · [**Confidentialité**](https://anderson76389.github.io/Kovelyx/confidentialite.html) · [**Conditions d'utilisation**](https://anderson76389.github.io/Kovelyx/conditions.html) · [**Contrôles d'indépendance**](./docs/CONTROLES_INDEPENDANCE.md)

---

<div align="center">

<img src="./assets/brand/kovelyx-logo.svg" alt="Logo Kovelyx" width="78">

### KOVELYX

**Windows · Linux · Android · Android TV**

*Votre univers multimédia, sur tous vos écrans.*

[Site officiel](https://anderson76389.github.io/Kovelyx/) · [Téléchargements](https://github.com/anderson76389/Kovelyx/releases) · [Problèmes et suggestions](https://github.com/anderson76389/Kovelyx/issues) · [Retour en haut ↑](#)

</div>
