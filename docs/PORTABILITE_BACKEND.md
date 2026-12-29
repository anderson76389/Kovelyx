# Reprise autonome de Kovelyx — backend portable hors Cloudflare

Le répertoire services/kovelyx-cloudflare/portable contient une version Node.js
du backend qui réutilise **les mêmes routes** et contrats que le Worker actuel.
Le stockage devient SQLite local et Better Auth reste chargé de l'authentification.
Aucune modification n'est imposée au Worker ou aux lecteurs des trois applications.

## Préparer une base indépendante

Prérequis : Python 3.11+, Node.js 22.13+ et ses dépendances installées par
npm ci depuis services/kovelyx-cloudflare.

Pour une nouvelle installation, depuis services/kovelyx-cloudflare :

    python3 portable/prepare.py --empty --output /dossier-prive/kovelyx.sqlite

Pour restaurer **ses vrais comptes** :
1. Télécharger une archive D1 chiffrée vérifiée et la tester hors ligne avec
   scripts/verify-private-backup.py et la clé privée de récupération.
2. Déchiffrer le SQL sur son ordinateur uniquement dans un répertoire privé
   temporaire, sans l'envoyer à GitHub ni le publier.
3. Depuis services/kovelyx-cloudflare :

    python3 portable/prepare.py --from-sql /chemin-prive/d1.sql --output /dossier-prive/kovelyx.sqlite

**La cible doit être inexistante**. L'outil ne remplace jamais une base
existante et ne se connecte pas à D1. Il contrôle l'export SQL en mémoire,
la cohérence des données, les empreintes médias/catalogues, les clés étrangères
et les comptes de lignes avant de rendre le fichier utilisable. Effacer ensuite
le SQL en clair temporaire.

## Préserver le secret d'origine

L'ancien secret BETTER_AUTH_SECRET doit être conservé **séparément** dans
un coffre-fort privé. Le mettre dans un fichier en lecture propriétaire
uniquement (chmod 600 sur Linux), jamais dans GitHub, ChatGPT ou les logs.
Sans le même secret, certaines sessions et PIN des profils peuvent devenir
invalides : ne pas annoncer une récupération identique.

Démarrage depuis services/kovelyx-cloudflare :

    export KOVELYX_DB_FILE=/dossier-prive/kovelyx.sqlite
    export KOVELYX_AUTH_SECRET_FILE=/dossier-prive/secret.txt
    node portable/server.mjs

Le serveur écoute par défaut **127.0.0.1:8788 seulement**.
Vérifier /ready, puis tester une connexion réelle, les profils, la
bibliothèque, les médias, les PIN et la synchronisation de deux sessions.

## Accès des trois applications

L'accès réseau nécessite un **reverse proxy HTTPS personnel**, un nom de
domaine, un certificat valide, des sauvegardes et un pare-feu. Ne jamais
exposer directement le port Node sur Internet.

    export KOVELYX_PUBLIC_URL=https://comptes.example.org
    export KOVELYX_BIND_HOST=0.0.0.0
    node portable/server.mjs

Le domaine ci-dessus est un exemple et n'est pas un serveur de secours réel.
Les inscriptions sont **fermées par défaut**, même en mode portable.
Ne les ouvrir volontairement que pendant une procédure d'inscription protégée.

### Changer de serveur dans les applications

Les versions Windows, Linux, Android et Android TV contiennent l'adresse
**KOVELYX_CLOUD_URL** choisie au moment du build, et permettent d'en choisir
une autre sans recompiler :

- avant la connexion : menu **⋮** de l'écran de connexion ;
- une fois connecté : **Paramètres > Compte > Serveur de comptes**.

L'application lit `https://<serveur>/.well-known/kovelyx`, affiche l'adresse
trouvée, demande confirmation, ferme la session actuelle puis revient à l'écran
de connexion. Seul **HTTPS** est accepté. Une session n'est jamais envoyée à un
autre serveur que celui qui l'a ouverte.

Le changement ne copie aucune donnée. Pour retrouver compte, profils, codes PIN
et bibliothèque, restaurer d'abord la base et le secret d'origine sur le nouveau
serveur (sections précédentes), puis le tester avant toute bascule.

### Ouverture sans serveur

Si le serveur ne répond pas (panne, quota, absence d'Internet), les applications
ouvrent le **dernier compte vérifié sur cet appareil** avec ses données locales,
puis revérifient la session dès que le serveur revient. Un refus explicite
(HTTP 401 ou identité différente) déconnecte toujours l'appareil.

- Un profil protégé demande son code PIN. Hors ligne, seul un code déjà validé
  en ligne sur cet appareil fonctionne ; les essais erronés sont ralentis.
- Une première connexion, ou une connexion après déconnexion, exige le serveur.
- Sous Linux, la session n'est pas conservée : le serveur est nécessaire à
  chaque lancement.

## Limites et sauvegardes à vie

- Répéter régulièrement une restauration privée dans une nouvelle base.
- Sauvegarder les bases et secrets **en deux lieux hors GitHub** ; protéger
  les clés de récupération et de signature séparément.
- Conserver copies des sources, licences, binaires natifs, outils de build,
  APK/EXE et dernières versions vérifiées.
- Contrôler régulièrement certificats, disque, performance et sécurité de
  Node et Better Auth.
- Garder Cloudflare en production tant qu'une migration réelle et des tests
  sur HONOR Magic V6, Android TV et Windows ne sont pas validés.

Les tests .github/workflows/portable-backend.yml utilisent des comptes
jetables et aucune clé réelle. Cela réduit la dépendance technique à
Cloudflare, sans garantir la disponibilité éternelle de son propre hébergeur,
des catalogues externes ou des canaux de téléchargement.
