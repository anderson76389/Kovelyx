# Kovelyx Cloud — comptes et synchronisation Cloudflare

> **Plan de secours autonome :** [backend portable Node.js + SQLite](../../docs/PORTABILITE_BACKEND.md). Il conserve les mêmes routes avec une base locale et peut importer un export D1 vérifié, mais exige de garder le secret Better Auth et de recompiler les clients avec l'URL du serveur de secours. Aucun déploiement ni bascule automatique n'est effectué.


**Objectif :** proposer des comptes Kovelyx autonomes sur Cloudflare Workers + D1 + Better Auth, sans aucun serveur de comptes historique. Ce dossier contient un Worker Cloudflare, une base D1, les tables Better Auth et des endpoints de profils et synchronisation.

## Mise en production réelle (comptes existants préservés)

**Un test GitHub vert n'est pas un déploiement.** Le workflow « Déployer … » ne publie rien sans déclenchement manuel et confirmation de sauvegarde. Pour mettre **votre** Worker D1 à jour avec les migrations déjà présentes dans ce dépôt, ouvrez le Codespace GitHub déjà connecté à **votre propre compte Cloudflare**, puis exécutez :

```bash
cd /workspaces/Kovelyx && git pull --ff-only && cd services/kovelyx-cloudflare && npm install && node scripts/setup.mjs
```

Le script protège les comptes existants : avant chaque migration sur une base existante, il **exporte la totalité de D1 en SQL** dans `~/Kovelyx-sauvegardes-D1/` (hors du dépôt et des artefacts GitHub), vérifie que le fichier n'est pas vide, puis applique les migrations D1 restantes et publie le Worker. Il conserve le secret Better Auth s'il existe déjà ; il **ne supprime aucun utilisateur**. Un échec de sauvegarde **arrête** la migration. Téléchargez et protégez la sauvegarde avant toute suppression de Codespaces ; elle contient des informations privées.

La dernière étape vérifie la **vraie URL HTTPS** du Worker par `/ready`, qui doit renvoyer `status: ok`, `schema: 0004_profile_media_gifs` et `profilePinSchema: 1` (migration D1 0005). Si votre Worker possède un sous-domaine différent, exportez d'abord `KOVELYX_CLOUDFLARE_URL=https://VOTRE-SOUS-DOMAINE.workers.dev` dans le terminal. **Ne publiez aucun token, mot de passe ou export D1.**

Ce contrôle atteste du Worker, de Better Auth et de la migration D1 nécessaires à la synchronisation ; il ne prouve pas qu'une vidéo lancée sur Windows reprend sur Android/TV. Ce dernier test nécessite le même compte, le même profil et une version Kovelyx intégrant les clients Cloudflare sur chaque appareil.


**Vérification du serveur réellement déployé :** `/health` indique seulement que le Worker répond ; `/ready` (après publication de la nouvelle version) contrôle sans écrire de données la présence de D1, du secret Better Auth, du schéma `0004_profile_media_gifs` et de la migration de PIN `profilePinSchema: 1`. Le workflow manuel [Diagnostic Cloudflare en production](../../.github/workflows/cloudflare-readiness.yml) effectue ce contrôle en lecture seule. Un résultat positif ne remplace pas un test de connexion et de synchronisation sur les trois appareils. Pour appliquer la migration sur la base réelle, utiliser uniquement le déploiement protégé avec sauvegarde D1 préalable. Aucun secret ni compte ne doit être envoyé à GitHub pour ce diagnostic.

**État des sources au 5 novembre 2026 :** les trois applications Android mobile, Windows et Android TV ont migré leur code de comptes, profils, bibliothèques, progression, éléments vus et préférences vers Cloudflare Workers + Better Auth + D1. Les tests automatisés de compilation et de schéma sont distincts d'un déploiement de production : vérifier le Worker et exécuter les migrations restantes après sauvegarde. La synchronisation multiappareils reste à valider sur appareils réels. La liaison TV par QR/code et la récupération de mot de passe ne sont pas encore disponibles.

## Réduction de la consommation Cloudflare (migration 0006)

- Les applications récentes demandent seulement les changements depuis un curseur monotone par profil. Les anciennes versions restent compatibles avec les lectures paginées existantes.
- Le premier chargement, un changement de profil, un redémarrage ou une restauration nécessitent une lecture complète. Le cache de lecture est borné (8 000 lignes et 4 millions de caractères sérialisés) et renouvelé après six heures ; il n'est pas conservé après déconnexion.
- Les écritures de progression et de contenu vu sont groupées par 25 maximum. Les révisions empêchent d'écraser une modification concurrente. Les suppressions conservent leur mécanisme durable existant.
- Les demandes de synchronisation courantes sont regroupées sur 10 secondes et le contrôle périodique en premier plan passe à deux minutes. Après une réponse de quota HTTP 429, les reprises du cycle principal sont espacées (15 minutes puis jusqu'à une heure).
- Ces changements diminuent surtout les appels HTTP et les lectures répétées. Les index, curseurs et lignes écrites restent comptabilisés par D1 : aucun quota gratuit ne peut être garanti indéfiniment.
- L'activation du protocole nécessite le Worker mis à jour et la migration additive 0006. Utiliser le déploiement protégé ou `scripts/setup.mjs` avec sa sauvegarde obligatoire. `/ready` doit alors annoncer `syncDeltaSchema: 1`. Avant ce déploiement, les clients conservent le protocole historique.

## Un hébergement gratuit sans pause 7 jours ?

Oui, Cloudflare Workers Free + D1 n'a pas de mise en pause automatique après sept jours d'inactivité comparable aux anciens hébergements. Mais **gratuit pour toujours n'est pas garanti** et le forfait a des limites :

- **Workers Free** : jusqu'à 100 000 requêtes/jour, 10 ms de CPU par requête (attention aux opérations de hachage des mots de passe).
- **D1 Free** : 5 Go au total, 500 Mo maximum par base, 5 millions de lignes lues/jour, 100 000 lignes écrites/jour.
- Lorsque les quotas gratuits sont dépassés, le service peut limiter/arrêter les requêtes jusqu'à la réinitialisation. **Le hachage Better Auth sur Workers Free doit être mesuré sur un vrai déploiement** : le code non testé peut dépasser 10 ms CPU. Si oui, ne passez pas au forfait payant sans en discuter.
- Sans SMTP tiers, le prototype ne propose pas de confirmation de mail ni de réinitialisation de mot de passe. **Ne pas ouvrir publiquement les inscriptions.**

Sources : [Workers limites](https://developers.cloudflare.com/workers/platform/limits/), [tarifs D1](https://developers.cloudflare.com/d1/platform/pricing/).

## Installation simplifiée — après autorisation Cloudflare

**Si `npx wrangler whoami` fonctionne déjà dans Codespaces**, il n'est pas nécessaire de se reconnecter. Ouvrir le terminal du Codespace et coller **une seule commande** :

```bash
cd /workspaces/Kovelyx && git pull --ff-only && cd services/kovelyx-cloudflare && npm install && node scripts/setup.mjs
```

Le script [`scripts/setup.mjs`](./scripts/setup.mjs) contrôle votre connexion, crée `kovelyx-accounts` dans l'Union européenne si la base n'existe pas, écrit son identifiant public dans `wrangler.toml`, applique la migration D1, déploie le Worker et crée un secret Better Auth **seulement s'il manque**. Il n'affiche pas le secret et ne demande pas de mot de passe utilisateur. **Les inscriptions restent fermées** après le déploiement.

Une fois terminé, copiez l'URL HTTPS `https://kovelyx-cloud....workers.dev` donnée par Wrangler et testez-la en ajoutant `/health`. Si une étape échoue, relevez le **message d'erreur sans aucune clé ou mot de passe** puis reprenez le script après correction : il réutilise la base et le secret déjà présents.

**Important :** l'identifiant public D1 est inscrit dans le `wrangler.toml` de votre Codespace, pas automatiquement envoyé dans GitHub. Pour retrouver ce réglage après suppression du Codespace, sauvegardez l'ID D1 ou validez seulement ce changement dans votre dépôt après contrôle. Ne commitez jamais les fichiers contenant des secrets.

Les sections ci-dessous constituent la **méthode détaillée alternative**, pas des étapes supplémentaires obligatoires si le script a réussi.

## Installation complète gratuite via GitHub Codespaces

**Prérequis :** votre compte Cloudflare, accès propriétaire au repo Kovelyx, et Node.js 22 minimum dans GitHub Codespaces. Ne jamais copier une clé ou un mot de passe dans GitHub ou la conversation.

### 1. Ouvrir Codespaces

Depuis [GitHub Kovelyx](https://github.com/anderson76389/Kovelyx), cliquez **Code → Codespaces → votre Codespace** puis, dans son terminal :

```bash
cd /workspaces/Kovelyx
git pull --ff-only
cd services/kovelyx-cloudflare
npm install
npx wrangler login --device --browser=false
```

Wrangler affiche un lien et un code d'autorisation dans le terminal. Ouvrez ce lien dans votre navigateur et validez le code. Cette méthode officielle de connexion **ne requiert pas `localhost:8976`** et fonctionne dans GitHub Codespaces. Ensuite, vérifiez la connexion avec `npx wrangler whoami`. **Aucun abonnement payant n'est nécessaire pour créer un Worker Free + D1.**

### 2. Créer votre base D1

```bash
npx wrangler d1 create kovelyx-accounts --location weur
```

La commande renvoie un **database_id** (UUID). Dans le panneau des fichiers Codespaces, ouvrez `services/kovelyx-cloudflare/wrangler.toml` et remplacez uniquement :

`database_id = "REPLACE_WITH_YOUR_D1_DATABASE_ID"`

par le vrai ID affiché par Cloudflare. Le nom de la base est déjà `kovelyx-accounts` et la liaison attendue est `DB`. L'identifiant D1 ne donne pas l'accès administrateur aux données, mais ne collez jamais de jetons API ou de secrets.

### 3. Installer les tables

```bash
npx wrangler d1 migrations apply DB --remote
```

Confirmez. La migration `migrations/0001_accounts_and_sync.sql` crée les tables `user`, `session`, `account`, `verification`, `rateLimit`, `kv_profiles` et `kv_sync`.

**Ne jamais** appliquer cette migration à une base déjà peuplée sans l'avoir sauvegardée et testée. Après changement de version de Better Auth, les migrations doivent être revérifiées contre la version installée.

### 4. Configurer la sécurité de l'API

```bash
openssl rand -hex 32 | npx wrangler secret put BETTER_AUTH_SECRET
```

Cette commande crée automatiquement un secret aléatoire fort et le stocke chez Cloudflare ; aucun mot de passe n'apparaît à l'écran. Conservez votre accès Cloudflare : sans ce secret, le Worker refusera d'activer les comptes. Ne créez **aucune** clé `service_role` (c'est propre à l'ancien Supabase).

### 5. Publier et tester

```bash
npx wrangler deploy
```

Wrangler affiche une URL HTTPS du type `https://kovelyx-cloud.VOTRE-SOUS-DOMAINE.workers.dev`. Vérifiez cette URL dans le navigateur en ajoutant `/health`. Vous devez voir une réponse JSON comportant `"status":"ok"`. **Ce test prouve que le Worker répond, pas encore que les comptes fonctionnent.**

Attention : le plafond **10 ms CPU sur Workers Free** peut empêcher Better Auth de gérer les mots de passe. Vérifiez les journaux Cloudflare, la connexion et les quotas avant diffusion.

### 6. Ajouter une seule variable sur GitHub

Ouvrez [Settings → Secrets and variables → Actions → Variables](https://github.com/anderson76389/Kovelyx/settings/variables/actions) puis **New repository variable** :

- **Name** : `KOVELYX_CLOUDFLARE_URL`
- **Value** : l'URL HTTPS du Worker, sans `/health`, par exemple `https://kovelyx-cloud.moncompte.workers.dev`.

Ce n'est **pas un secret** : il s'agit de l'URL publique du serveur.

Les deux anciens réglages GitHub Actions `KOVELYX_CLOUD_URL` et `KOVELYX_CLOUD_PUBLISHABLE_KEY` ne sont **plus utilisés par les nouveaux workflows**. Vous pouvez les supprimer de GitHub Actions lorsqu'aucun autre workflow ne les utilise. Ne les confondez surtout pas avec le secret `KOVELYX_ANDROID_SIGNING_BUNDLE` : **gardez votre signature APK**.

### 7. Recompiler les applications

Après avoir enregistré la variable, il faut publier **de nouveaux fichiers** :

- [Windows](https://github.com/anderson76389/Kovelyx/actions/workflows/windows.yml) : Run workflow si disponible.
- [Android mobile + Android TV signés](https://github.com/anderson76389/Kovelyx/actions/workflows/publish-signed-android.yml) : Run workflow → `all` (nécessite votre secret JKS déjà créé).
- Les anciennes APK Debug ne sont pas forcément installables au-dessus des nouvelles APK signées ; sauvegardez les données et vérifiez signature, `versionCode` et `applicationId`.

### 8. Créer le premier compte, puis fermer les inscriptions

Les inscriptions sont **fermées par défaut** pour protéger votre base contre les inscriptions abusives.

Pour créer un compte de test, dans le terminal :

```bash
printf 'true' | npx wrangler secret put KOVELYX_REGISTRATION_OPEN
```

Dans une application **réellement recompilée** avec votre Worker, utilisez **Créer un compte**, saisissez un e-mail et un mot de passe fort d'au moins 12 caractères. Connectez-vous ensuite sur un second appareil avec le même compte. Si cela échoue, contrôlez Cloudflare Workers → votre Worker → Observability/Logs et n'ouvrez pas les inscriptions au public.

Immédiatement après la création de vos comptes de test :

```bash
printf 'false' | npx wrangler secret put KOVELYX_REGISTRATION_OPEN
```

Ne laissez pas les inscriptions publiques ouvertes sans anti-bot (Cloudflare Turnstile), confirmation e-mail et politique de confidentialité adaptée.

### 8 bis. Assistant sécurisé pour créer le premier compte (recommandé)

Après le déploiement réussi et la vérification `/health`, retournez dans **le Codespace** et exécutez :

```bash
cd /workspaces/Kovelyx && git pull --ff-only && cd services/kovelyx-cloudflare && python3 scripts/first-account.py
```

Le terminal vous demandera l'adresse e-mail puis **deux fois le mot de passe sans l'afficher**. Cet assistant ouvre temporairement les inscriptions, crée votre utilisateur sur votre Worker, **referme les inscriptions**, vérifie la connexion par jeton et crée un profil `Principal` dans D1. Il ne publie ni e-mail ni mot de passe dans GitHub.

Ne partagez pas les sorties contenant des identifiants, et surtout aucun jeton. Si le script échoue après avoir ouvert les inscriptions, assurez-vous que l'accès est fermé en exécutant :

```bash
printf 'false' | npx wrangler secret put KOVELYX_REGISTRATION_OPEN
```

**Attention :** le premier compte ne signifie pas encore que les favoris/historiques de toutes les applications sont synchronisés. Les adaptations des clients et les tests sur appareils restent nécessaires.

### 9. Faire ses sauvegardes

Les données **restent chez Cloudflare, pas sur GitHub Pages**. Exportez régulièrement un dump privé de D1 avec Wrangler ou une méthode prise en charge par Cloudflare, stockez-le hors de GitHub, puis testez sa restauration. Les comptes **ne sont pas garantis à vie sans sauvegardes** ni contrôle de l'hébergement.

## Architecture de la première version

| Route | Méthode | Protection | État |
|---|---|---|---|
| `/health` | GET | Publique | Implémentée |
| `/ready` | GET | Publique, lecture seule | Contrôle D1, tables Better Auth et migration `0004` (images privées et GIF) ; HTTP 503 si non prêt |
| `/api/auth/sign-up/email` | POST | Inscriptions fermées par défaut | Implémentée via Better Auth |
| `/api/auth/sign-in/email` | POST | Rate limiting Better Auth / D1 | Implémentée |
| `/api/auth/get-session` | GET | Session Better Auth | Implémentée |
| `/api/auth/sign-out` | POST | Session Better Auth | Implémentée |
| `/v1/me` | GET | Jeton Bearer valide | Implémentée |
| `/v1/profiles` | GET/POST | Jeton Bearer, propriétaire vérifié | Implémentée |
| `/v1/sync` | GET/POST | Jeton Bearer, propriétaire du profil, révisions | Implémentée |
| Avatar/bannière R2 | — | — | Pas encore implémenté |
| Connexion TV QR/code | — | — | Pas encore implémentée |
| Réinitialisation e-mail | — | SMTP requis | Pas encore implémentée |
| Sync auto des écrans dans les 3 apps | — | — | À migrer : les routes seules ne suffisent pas |
| Suppression définitive de compte | — | — | Pas encore implémentée ; ne pas exposer un faux bouton |

## Sécurité et données personnelles

L'authentification s'appuie sur [Better Auth](https://better-auth.com/docs/) et ses schémas D1. Les données de synchronisation sont **scopées par ID du compte et du profil dans chaque requête**, avec une clé étrangère composite et une limite de taille. Une révision est exigée pour les modifications concurrentes et retourne HTTP 409 en cas de conflit. **La base D1 n'a pas le RLS de PostgreSQL/Supabase** : l'isolation est implémentée par les requêtes du Worker, à tester en live avec deux comptes avant ouverture.

Ne pas synchroniser mots de passe, clés API de débrideurs, secrets OAuth, tokens d'accès ou fichiers personnels bruts. Les profils et données d'anciens services de comptes ne sont pas automatiquement transférés.

**État d'avancement :** le serveur et les premiers clients de connexion sont versionnés dans le dépôt. Pas de garantie de synchronisation intégrale, de session conservée après redémarrage, de déploiement Cloudflare effectif, de sécurité production ni de compatibilité sur tous les appareils avant tests.

## Version web

`public/web/` contient une version web légère, servie par ce même Worker à l'adresse `/web/`. Les fichiers statiques ne comptent pas dans les requêtes du Worker, et le mot de passe n'est envoyé qu'à ce serveur.

- Elle lit le compte, les profils, les collections, la bibliothèque et les extensions par lien. Elle écrit au format des applications la progression, les titres vus, la bibliothèque et les réglages du profil.
- Peu de requêtes : une copie locale (`LocalCopy`) garde les collections par empreinte, et `mode=delta` ne rend que les nouveautés. Une page rechargée fait 2 appels au Worker. La progression part en quittant la vidéo, à la pause (une fois par minute au plus) et toutes les dix minutes. La copie est effacée à la déconnexion.
- Sous-titres : ceux des extensions, un fichier, ou les pistes que le navigateur montre. Les sous-titres internes d'un MKV restent invisibles dans la plupart des navigateurs.
- Les affiches personnalisées (Better Posters, RPDB, autre modèle) suivent les mêmes règles que `CustomPosterUrlResolver`. L'affiche d'origine revient si le service n'a pas le titre.
- Interface du lecteur : `public/web/lecteur/` est la page du lecteur PC (`player-ui`), copiée par `npm run lecteur` et posée sur la vidéo du navigateur. Après un changement du lecteur PC, relancez cette commande : `npm test` échoue si la copie n'est plus à jour. Seuls `pont.js` et `adaptations.css` sont propres au web.
- Menu : à gauche, comme la barre de Kovelyx TV (`LegacySidebarButton` dans `MainActivity.kt`) : 72 px avec les icônes, ouvert au survol ou au clavier. Sur téléphone, il s'ouvre avec le bouton « Menu ».
- Paramètres : mêmes rubriques, mêmes noms et même ordre que l'application PC. Une entrée qui n'existe que dans l'application reste visible, grisée.
- Moteurs : celui du navigateur, Shaka Player 5.4.0 (`vendor/shaka`, Apache 2.0, version compilée d'origine) ou VLC. ExoPlayer n'existe que pour Android.
- Icônes : Material Symbols Rounded (Google, Apache 2.0) dans `icones.svg`. Police : JetBrains Sans (OFL).
- Réglages du profil : `synchro.js` relie langues du son et des sous-titres, épisode suivant, thème, largeur des affiches, badges de taille, floutage et Continuer à regarder aux mêmes lignes `profile_settings` que les applications. Un envoi ne change que la valeur choisie et garde les autres clés. Sans réseau, le choix attend dans `kovelyx.web.attente`. Une ligne d'apparence absente n'est jamais créée : elle remplacerait les réglages d'une application pas encore synchronisée.
- Nouveautés des autres appareils : lues au retour sur l'onglet (une minute au moins après la dernière lecture), puis toutes les cinq minutes, jamais pendant une vidéo.
- Les réglages propres à chaque appareil dans les applications (vitesse, couleurs des sous-titres, moteur) restent dans le navigateur (`kovelyx.web.reglages`).
- Collections (`collections.js`) : créer, renommer, ranger, masquer, supprimer, et ajouter des listes TMDB, Trakt ou d'extension. « Enregistrer » envoie le document entier par blocs de 6 000 caractères (un appel au Worker par bloc, 6 en parallèle), puis le rend visible d'un coup. Changer seulement l'ordre ou l'affichage n'envoie que la disposition. Les clés inconnues sont gardées, et un changement fait ailleurs entre-temps bloque l'envoi. Les filtres « Découverte TMDB » se règlent dans l'application.
- Trakt (`trakt.js`) : listes publiques avec l'identifiant client partagé par le profil ; connexion par code avec le secret client de la personne, gardé dans le navigateur. Une fois connecté, la lecture et les titres marqués comme vus partent aussi vers Trakt, sans passer par le Worker.
- Passages (`passages.js`) : intros, récaps et génériques de TheIntroDB (`api.theintrodb.org`), qui accepte les pages web. IntroDB (`api.introdb.app`) n'accepte que son propre site.
- Pas dans la version web : Simkl, MDBList, notifications, P2P, CloudStream.
- Les vidéos vont du débrideur au navigateur, jamais par ce serveur. Seul AllDebrid est pris en charge : Real-Debrid et Torbox refusent les appels venant d'un navigateur.
- Langue du son : `pistes.js` lit le fichier chez l'hébergeur (MKV, MP4), liste ses pistes dans le menu « Audio » et change de piste pendant la lecture, avec Media Source. La langue préférée est choisie dès l'ouverture. Mediabunny 1.66.8 (`vendor/mediabunny`, MPL 2.0) fait la lecture du fichier. Il décode aussi le Dolby Digital et le DTS, réécrits en stéréo. Le TrueHD n'est pas décodé.
- Condition : l'hébergeur doit accepter les pages web (CORS). Sinon la vidéo se lit comme avant avec sa piste par défaut, et le menu « Audio » dit pourquoi il n'y a pas de choix. Un son Dolby ou DTS peut alors rester muet : la page propose VLC.
- Elle est mise en ligne avec le Worker, par le déploiement manuel habituel. Une fusion seule ne la publie pas. Le serveur portable ne la sert pas encore.

Tests : `npm test` pour les règles, puis `node tests/web-e2e.mjs` dans un vrai Chromium (demande Playwright et ffmpeg).
