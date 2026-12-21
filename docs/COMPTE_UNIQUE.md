# Compte et synchronisation Kovelyx

Connectez-vous au même compte sur vos appareils, puis sélectionnez le même profil. Chaque profil possède son propre identifiant. Deux profils portant le même nom peuvent avoir des historiques différents.

## Ce qui se synchronise

| Données | Comportement |
| --- | --- |
| Bibliothèque, historique et reprise de lecture | Les changements suivent le profil sélectionné. |
| Photos et fonds personnels | Modifiez-les sur Android mobile, Windows ou Linux. La TV reçoit les changements du compte. |
| Catalogues, extensions et préférences compatibles | La synchronisation respecte le profil. Le partage entre profils reste une action distincte. |
| Fichiers téléchargés sur un appareil | Ils restent sur cet appareil. |

Le sélecteur de profils actualise les images à son ouverture et pendant qu’il reste visible. Une image inchangée est réutilisée depuis le cache. Le fond par défaut reprend la couleur de l’avatar. Un GIF fournit une teinte stable à partir de sa première image. Un fond choisi manuellement reste prioritaire.

## Si une modification tarde à apparaître

1. Vérifiez le compte et le profil sur les deux appareils.
2. Vérifiez leur accès au réseau, puis ouvrez le sélecteur de profils.
3. En cas d’indisponibilité du service, conservez vos données locales et réessayez après le retour de la connexion.

## Exploitation du service

Kovelyx Cloud utilise Cloudflare Workers, D1 et Better Auth. Les inscriptions publiques sont fermées par défaut. La publication des applications et le déploiement du serveur sont deux opérations distinctes.

Avant toute migration, conservez une sauvegarde vérifiée de D1 hors du dépôt. Le [guide du service](../services/kovelyx-cloudflare/README.md) décrit le déploiement, la configuration de `KOVELYX_CLOUDFLARE_URL` et le contrôle de `/ready`.

- [Restauration et confidentialité](RESTAURATION_CLOUDFLARE_ET_CONFIDENTIALITE.md)
- [Portabilité du service](PORTABILITE_BACKEND.md)
- [Vérifications sur appareils](RECETTE_STABILISATION.md)
