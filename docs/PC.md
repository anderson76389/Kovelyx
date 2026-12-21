# 🖥️ Guide PC — Kovelyx Desktop

## Choisir le téléchargement

| Plateforme | Installation courante |
| --- | --- |
| Windows 10 ou 11 x64 | Ouvrez l’installateur `Kovelyx-Windows-Setup-….exe`. Il installe le runtime Java et les composants fournis. |
| Linux x86_64 | Rendez l’[AppImage exécutable](./LINUX.md) puis lancez-la. Certaines bibliothèques système restent nécessaires. |

Utilisez la [dernière version publiée](https://github.com/anderson76389/Kovelyx/releases/latest). Si vous disposez déjà d’une installation MSI, portable, DEB ou RPM, consultez le [guide des formats et mises à jour](RELEASES.md) avant de changer de format.

Les [compilations Windows](https://github.com/anderson76389/Kovelyx/actions/workflows/windows.yml) et [Linux](https://github.com/anderson76389/Kovelyx/actions/workflows/linux.yml) contiennent aussi des paquets de test temporaires. Vérifiez le résultat du workflow et le commit avant d’utiliser une archive.

## Première ouverture sur Windows

1. Installer via `Kovelyx-Windows-Setup-….exe` (ou choisir la version portable et extraire tous ses fichiers).
2. Vérifier le nom Kovelyx dans le menu Démarrer et l'icône.
3. Ouvrir l'application en mode invité si aucun serveur de compte n'est configuré.
4. Créer un profil et tester une image depuis **Profils → Modifier → Choisir une photo depuis mon PC**.
5. Tester un fond depuis le même écran ; sauvegarder et redémarrer pour vérifier la persistance.
6. Ajouter les extensions **que vous êtes autorisé à utiliser**, essayer une vidéo, les pistes et les sous-titres.

Les photos personnelles sont copiées dans `%APPDATA%\Kovelyx\profile-media` et ne sont pas partagées automatiquement avec un compte en ligne.

## Configurer Trakt et MDBList sur Windows

Dans **Paramètres → Suivi → Configurer les clés Trakt et MDBList**, renseignez les identifiants OAuth de vos propres applications :

- **Trakt :** `Client ID` et `Client Secret` créés depuis [Trakt — OAuth Applications](https://trakt.tv/oauth/applications). La version Windows emploie l'autorisation par code affiché à l'écran.
- **MDBList :** `Client ID` de votre application MDBList. La connexion utilise aussi un code d'autorisation.

Cliquez sur **Enregistrer**, puis **Connecter Trakt** ou **Connecter MDBList**, et autorisez Kovelyx dans le navigateur. Sans identifiants, les boutons restent désactivés : le code ne peut pas inventer de clés valides. Le site web de Ma-Collection n'est pas nécessaire pour connecter ces services.

Les valeurs sont mémorisées **localement sur votre PC** dans le stockage de Kovelyx, pas dans GitHub. Actuellement, elles ne sont **pas chiffrées** : évitez de les utiliser pour des services sensibles ou de partager ce dossier. Ce sont des identifiants d'application, pas votre mot de passe Trakt/MDBList. Vous pouvez les effacer dans le même écran. Les connexions réseau et permissions réelles doivent être testées avec votre compte.

Les crédits du code d'origine restent documentés dans [PROVENANCE.md](PROVENANCE.md) pour respecter les licences. L'identité et le lien de l'application publiés dans Kovelyx PC sont ceux de [Kovelyx](https://github.com/anderson76389/Kovelyx).

## Sécurité des téléchargements

Chaque artefact généré par le workflow contient des fichiers `.sha256`. Avant d'installer une archive téléchargée, vérifier son origine GitHub et comparer les empreintes :

```powershell
Get-FileHash -Algorithm SHA256 .\Kovelyx-Windows-Setup-*.exe
```

Les exécutables expérimentaux peuvent être **non signés**. Cela peut déclencher un avertissement SmartScreen ; cela ne prouve ni qu'ils sont sûrs ni qu'ils sont malveillants. Ne désactivez pas les protections Windows pour tester.

## Mise à jour depuis l'application

Le bandeau de mise à jour apparaît automatiquement lorsqu'une Release GitHub plus récente **et compatible avec votre format d'installation** est disponible. Cliquez une fois sur « Mettre à jour » : Kovelyx télécharge et vérifie le paquet, puis lance automatiquement la mise à jour adaptée à votre installation.

| Installation actuelle | Comportement prévu |
|---|---|
| Windows avec Setup.exe / MSI | Un seul clic : télécharge et vérifie le MSI officiel, ferme Kovelyx, installe sans assistant interactif, puis relance l'application (Windows peut demander l'autorisation administrateur) |
| Windows portable (ZIP) | Prépare et remplace les fichiers après fermeture, en conservant une sauvegarde du dossier précédent |
| Linux AppImage | Remplace le fichier après fermeture, avec possibilité de conserver une sauvegarde |
| Linux DEB / RPM | Ouvre le gestionnaire de paquets du système (validation éventuelle de l'administrateur) |
| Linux Flatpak | Mises à jour gérées par Flatpak ; pas d'installation directe dans Kovelyx |

Toutes les versions publiées doivent avoir un **nom de version identique dans l'application et sur GitHub** ainsi qu'une empreinte `.sha256` correspondante. Si le paquet ou sa signature de contrôle ne correspond pas, l'installation est bloquée. Le processus ne désinstalle pas intentionnellement les profils ou les paramètres locaux.

**Ce n'est pas un téléchargement par différences** : le nouveau paquet complet est téléchargé en arrière-plan depuis Kovelyx. Les formats de mise à jour et le redémarrage doivent être testés sur Windows et plusieurs distributions Linux. Les copies de sauvegarde portables prennent de l'espace disque.

## Données et mises à jour

- **Paramètres Windows :** `%APPDATA%\Kovelyx`
- **Cache Windows :** `%LOCALAPPDATA%\Kovelyx\Cache`
- **Images personnelles Windows :** `%APPDATA%\Kovelyx\profile-media`

Faire une **copie** de ces données avant un changement important de version. Un `Setup.exe` ne garantit pas à lui seul un mécanisme de mise à jour automatique : la logique de mise à jour doit être testée.

## Dépannage : « Échec du chargement » des films et séries

Cet écran concerne les **métadonnées de l'œuvre**, pas automatiquement le serveur de comptes Kovelyx.

La récupération utilise les extensions de métadonnées installées, puis TMDB si une configuration valide est disponible. Installez votre extension de métadonnées (par exemple AIO Metadata) pour les fiches ; aucun fournisseur public caché n’est appelé.

Si toutes les fiches échouent :
1. Vérifier les extensions dans **Paramètres → Extensions** : une extension fournissant la ressource `meta` doit être activée et son manifeste accessible.
2. Vérifier une fiche avec identifiant IMDb (`tt...`). Les références uniquement `tmdb:...` demandent une source capable de convertir/résoudre l'identifiant.
3. Dans **Paramètres → TMDB**, activer l'enrichissement et renseigner une clé API TMDB valide pour couvrir les œuvres non résolues par IMDb.
4. Si l'erreur persiste, noter l'identifiant de la fiche et le message exact affiché. Un serveur de compte indisponible ne signifie pas que tous les fournisseurs de métadonnées sont hors ligne.

Le mécanisme de secours ne touche ni aux profils, ni aux catalogues, ni aux sources de lecture. Son objectif est de garder les fiches accessibles même lorsqu'une extension de métadonnées est absente.

## Tester et signaler

Utiliser le [plan de vérification PC](./TESTS_PC.md). Pour chaque anomalie, joindre la version du fichier, les étapes de reproduction, le résultat attendu, le résultat constaté et les journaux non sensibles. La compilation verte n'est **pas** une certification de toutes les fonctionnalités.

## Indépendance et licences

Le code est dérivé de NuvioDesktop (GPLv3). Certains binaires natifs et liens hérités restent à auditer. Voir [provenance](./PROVENANCE.md) et [audit des dépendances](./AUDIT_DEPENDANCES.md). Le logiciel n'inclut pas de contenus tiers.
