# Kovelyx — recette finale de stabilisation

Pour installer Kovelyx, consultez les [téléchargements actuels](RELEASES.md).

## Bilan historique du 19 décembre 2026

Les quatre applications de la **v1.1.1369** proviennent du commit `f29da849528cc3fa89042822b8ff49d4c3722432`. Les preuves ci-dessous portent sur les essais automatisés.

| Vérification | Résultat |
| --- | --- |
| [Tests Android](https://github.com/anderson76389/Kovelyx/actions/runs/50536094553) | Sur TV, 2 216 tests réussis, aucun échec et un test ignoré qui exige une URL vidéo externe. |
| [Publication des quatre versions](https://github.com/anderson76389/Kovelyx/actions/runs/50536094554) | Signatures des APK identiques à celles de la v1.1.1368. Tailles et empreintes des fichiers vérifiées avant publication. |
| [Android mobile](https://github.com/anderson76389/Kovelyx/actions/runs/50538031518) et [Google TV](https://github.com/anderson76389/Kovelyx/actions/runs/50538031529) | Installation et démarrage sur émulateur. Navigation à la télécommande sur TV. |
| [Windows](https://github.com/anderson76389/Kovelyx/actions/runs/50536094599) et [Linux](https://github.com/anderson76389/Kovelyx/actions/runs/50536094589) | Compilation et tests de bureau réussis. |

## Contrôles automatiques

- Les téléchargements publics sont un EXE, une AppImage et deux APK distincts. Chaque fichier possède son empreinte SHA-256.
- Le pipeline de publication vérifie le certificat des deux APK, le maintien de
  la signature par rapport à la Release stable précédente, et les jobs Windows,
  Linux, français et fonctionnels du même commit.
- Les tests Android mobile/TV, la compilation avec les domaines Nuvio bloqués,
  les contrôles de dépendances et la publication ont réussi pour ce commit.
- Les sauvegardes D1 chiffrées sont programmées et contrôlées. L'archive native
  `native-vault-v1` est conservée séparément.
- Le backend portable Node/SQLite et les tests de coupure réseau sont présents.
  **Une vraie restauration des comptes avec la clé privée reste à faire.**

Le workflow `.github/workflows/stability-watchdog.yml` vérifie une fois par
semaine les 4 installateurs et leurs 4 fichiers de contrôle, la provenance
du tag, l’archive native, le dernier export chiffré D1, la
protection de `main`, les anciennes PR, la disponibilité et le schéma de `/ready`.
Les avertissements (branche non protégée, PR anciennes) ne sont pas confondus
avec un échec technique. Il n'efface ni base, ni Release, ni branche.

## Réception sur appareils : critères indispensables

Toutes les vérifications suivantes doivent se faire avec une **installation
existante**, sans désinstaller l'application et sans effacer les données.

| Plateforme | Essais de réception |
| --- | --- |
| HONOR Magic V6 / Android | Mise à jour par bannière sans réinstallation ; identité et connexion ; navigation et lecture ; lecteur externe ; favoris, bibliothèque, ajout/retrait et progression ; relance et permissions. |
| Android TV / Google TV | Mise à jour en place ; démarrage et navigation télécommande/D-pad ; paramètres par couples, mode invité, profils, lecture et reprise ; suppression des addons ; sessions longues, sortie de veille. |
| Windows | Installation par EXE, mise à jour et réouverture ; lecture/lecteur externe ; bibliothèque et profils ; absence de processus persistant non souhaité après fermeture. |
| Linux x86_64 | Essai de l’AppImage publiée sur une distribution compatible ; première exécution, lecture, liens, mise à jour et fermeture ; vérifier libmpv/WebKitGTK/codecs système. |

**Scénario commun** : ajouter une œuvre sur mobile, contrôler l'apparition sur
Windows et TV, marquer comme vue, vérifier la progression, supprimer, fermer puis
relancer les applications et confirmer l'état sur les trois appareils. Tester
séparément l'import et le partage volontaire des extensions/catalogues selon le
profil. Les catalogues externes peuvent dépendre de leurs fournisseurs.

### Dernier essai commun avec Ma-Collection

- [ ] Sur un profil de test, importer deux dossiers depuis le Studio et vérifier leur ordre sur PC, téléphone et TV. Confirmer que le deuxième profil reste inchangé.
- [ ] Hors ligne, masquer un dossier sur le téléphone. Renommer ce dossier sur le PC connecté. Rétablir le réseau puis vérifier que les deux changements persistent après redémarrage.
- [ ] Sur TV, sélectionner une fiche indisponible pendant la coupure. Rétablir la connexion, passer sur une autre fiche puis revenir. Le titre et ses informations doivent apparaître sans relancer l’application.
- [ ] Contrôler la progression dans le [Studio](https://anderson76389.github.io/Ma-Collection/), télécharger l’historique puis se déconnecter. Le panneau doit se vider et désactiver l’export.

Consigner la version, le modèle, le système et le résultat de chaque étape. Garder les exports de profils sur un support privé.

**Mesures à relever avant/après 3 mises à jour** : taille réelle du stockage
application + cache + téléchargements, RAM au repos/en lecture, CPU en lecture,
énergie sur Android, mémoire TV après 1–2 heures, volume de trafic au repos.
Comparer les mêmes scénarios sur un appareil réel. Ne supprimer aucun cache
contenant des téléchargements ou données utilisateur sans preuve.

## Backend et indépendance : critères indispensables

1. Contrôler en lecture seule `/ready` de **son propre Worker** :
   `schema=0004_profile_media_gifs`, `profilePinSchema=1`,
   `catalogueSnapshotSchema=1`. Un code 200 de `/health` seul ne suffit pas.
2. Tester PIN, médias des profils, bibliothèque, progression et suppression
   entre trois appareils réels, avec un compte de test distinct si possible.
3. Tester le lancement et une lecture avec les anciens domaines Nuvio bloqués
   sur le réseau. Distinguer les flux demandés aux addons tiers des connexions
   d'infrastructure de Kovelyx. Aucun audit de chaînes ne prouve à lui seul
   le trafic réel DNS/TLS.
4. Restaurer **hors production** une sauvegarde D1 avec **sa clé privée** ;
   comparer comptes, PIN, médias, catalogues, bibliothèque et progression avec
   la source. Ne pas transférer de clé privée, SQL en clair ou secret Better Auth
   dans GitHub ni dans une conversation.
5. Préparer une instance portable sur un domaine HTTPS personnel, en test ;
   respecter la signature APK et l'identifiant de paquet lors d'une future
   migration. Voir [PORTABILITE_BACKEND.md](PORTABILITE_BACKEND.md) et
   [RESTAURATION_CLOUDFLARE_ET_CONFIDENTIALITE.md](RESTAURATION_CLOUDFLARE_ET_CONFIDENTIALITE.md).
6. Vérifier les obligations de redistribution des composants natifs, y compris
   les anciens commits MPVKit mentionnés dans [PROVENANCE.md](PROVENANCE.md).

## GitHub : verrouiller la maintenance

- Depuis **Settings → Rules → Rulesets**, cibler `main` : empêcher la
  suppression/force-push, exiger une PR et les contrôles requis. Régler les
  exceptions et vérifier les droits du compte avant activation. Le connecteur
  du projet ne peut pas modifier directement cette protection administrative.
- Conserver la politique **4 premières + 4 dernières Releases** et l'archive
  native séparée ; ne jamais effacer automatiquement les tags utilisés par
  l'application, ni remplacer une Release déjà distribuée.
- Les nouveaux rapports de dépendances sont conservés comme **artifacts GitHub Actions** pendant 30 jours sans créer de commit automatique ; les copies présentes dans `docs/` peuvent être historiques.
- Examiner les PR ouvertes anciennes **individuellement** : ne pas fusionner
  des corrections datant d'une ancienne architecture sans tests comparatifs.
- Après validation, éviter les nouvelles fonctionnalités : n'accepter que
  correctifs reproductibles, sécurité et compatibilité, avec tests et
  publication signée sur le même commit.
- Vérifier régulièrement les dépendances et avis de sécurité (Gradle, npm,
  bibliothèques natives, Node, codecs), la date d'expiration des certificats,
  les restaurations et la consommation de stockage.
- Conserver les sauvegardes chiffrées, sources et outils **hors GitHub** :
  les artifacts de sauvegarde GitHub sont limités à 90 jours.

## Condition de clôture

Projet en maintenance stable **seulement quand** : contrôles CI verts,
publication signée complète, essais physiques validés, flux réseau vérifié,
restauration privée testée, schéma backend de production confirmé et `main`
protégée. Tout échec doit être reproduit, corrigé puis testé **avant** une
nouvelle publication. Ces conditions améliorent la durabilité sans promettre
une indépendance absolue vis-à-vis de l'OS, des catalogues ou de l'hébergeur.
