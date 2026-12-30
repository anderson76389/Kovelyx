# Bibliothèques conservées dans Kovelyx

`maven/androidx/media3` contient Media3 1.8.0, le nom actuel d'ExoPlayer : les fichiers compilés et leur code source, téléchargés du dépôt officiel de Google et contrôlés avec ses empreintes (`media3.sha256`).

- Android mobile et Android TV se compilent uniquement avec cette copie. Si Google retirait Media3, rien ne changerait.
- Les variantes adaptées à Kovelyx (`lib-exoplayer-release.aar`, etc.) sont dans `apps/*/libs`.
- Pour changer de version : modifier les trois `libs.versions.toml`, puis lancer `python3 scripts/vendor-media3.py`.

Media3 appartient à The Android Open Source Project et reste sous licence [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0), dont le texte est dans [LICENSE-media3.txt](./LICENSE-media3.txt).
