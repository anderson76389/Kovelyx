# Kovelyx sur Linux — même application PC que Windows

La version Linux utilise les **mêmes sources Kotlin Multiplatform / Compose Desktop**
que Windows : interface, bibliothèque, profils, moteur de lecture et synchronisation.
Les composants natifs du lecteur sont compilés pour Linux (JNI + libmpv) ;
les sources du moteur sont conservées dans le dépôt.

## Formats de téléchargement

La [dernière publication](https://github.com/anderson76389/Kovelyx/releases/latest) propose l’**AppImage x86_64** et son empreinte SHA-256. Les paquets DEB et RPM restent testés dans les [compilations Linux](../.github/workflows/linux.yml).

Les paquets sont prévus pour **x86_64 (Intel/AMD 64 bits)**. Ce ne sont pas
des binaires ARM64/aarch64 : Raspberry Pi et certains PC ARM nécessitent un
autre build natif. La compatibilité dépend aussi de glibc, du serveur graphique
(X11/Wayland/XWayland), des codecs, du pilote GPU et des bibliothèques du système.

**Le runtime Java est inclus.** Les bibliothèques GTK, WebKitGTK 4.1,
libmpv, GStreamer et leurs codecs restent des dépendances Linux à installer
avec le gestionnaire de paquets. DEB et RPM déclarent leurs dépendances ;
un AppImage n'est pas forcément totalement autonome pour l'audio/vidéo.

## Installation

Pour vérifier le fichier, téléchargez aussi son fichier `.sha256` et remplacez `VERSION` par le numéro de version dans les commandes suivantes.

    sha256sum -c Kovelyx-Linux-x86_64-vVERSION.AppImage.sha256

Pour lancer l’AppImage, rendez-la exécutable.

    chmod +x Kovelyx-Linux-x86_64-vVERSION.AppImage
    ./Kovelyx-Linux-x86_64-vVERSION.AppImage

### Paquets de test DEB et RPM

Si vous disposez du paquet correspondant, choisissez uniquement le format adapté à votre système.

Sur Debian ou Ubuntu, utilisez la commande suivante.

    sudo apt install ./Kovelyx-Linux-amd64-vVERSION.deb

Sur Fedora, utilisez la commande suivante.

    sudo dnf install ./Kovelyx-Linux-x86_64-vVERSION.rpm

## Compilation depuis les sources (Linux x86_64)

Prérequis : JDK 21, Android SDK/Gradle si demandé, Python 3.12, compilateur
C++, pkg-config, libmpv-dev, WebKitGTK 4.1-dev, GTK 3, X11, rpm, fakeroot,
cpio et appimagetool.

Le workflow [Kovelyx Linux](../.github/workflows/linux.yml) installe les
dépendances et lance les tests et tâches de packaging sur Ubuntu :

    cd apps/desktop
    ./gradlew :composeApp:desktopTest \
      :composeApp:packageReleaseDeb \
      :composeApp:packageReleaseRpm \
      :composeApp:packageReleaseAppImage \
      -Pnuvio.desktop.versionName=VERSION --no-daemon

La propriété Gradle porte un ancien nom technique conservé pour compatibilité
avec les binaires et scripts ; ce n'est pas une API Nuvio.

## Publications futures sans casser les autres versions

Le workflow Linux génère AppImage, DEB, RPM et leurs tests, puis un artefact
vérifié lié au commit. Le script
[scripts/publish-verified-preview.py](../scripts/publish-verified-preview.py)
attend désormais les quatre preuves du **même commit** : Windows, Linux,
Android et Android TV, plus les contrôles fonctionnels.

Consultez le [guide des publications](RELEASES.md) pour le choix des fichiers et la conservation des anciennes versions.

## Tests manuels avant version stable

Les tests de compilation et de métadonnées ne prouvent pas la lecture de
chaque vidéo. Tester Ubuntu, Debian, Fedora : démarrage et fermeture,
pochettes, lecteurs audio/vidéo, sous-titres, catalogues et extensions,
profils, stockage, veille et consommation RAM/CPU. Sur Wayland, certains
composants peuvent utiliser XWayland. Pour un compte synchronisé, fournir
un backend Kovelyx HTTPS opérationnel, sans dépendance à Nuvio.
