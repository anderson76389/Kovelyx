Mediabunny 1.66.8 (https://github.com/Vanilagy/mediabunny, MPL-2.0), fichiers compilés d'origine des paquets npm :

- `mediabunny.js` : `mediabunny`, `dist/bundles/mediabunny.min.mjs`
- `ac3.js` : `@mediabunny/ac3`, `dist/bundles/mediabunny-ac3.min.mjs` (décodeur Dolby de FFmpeg, LGPL 2.1)
- `dts.js` : `@mediabunny/dts`, `dist/bundles/mediabunny-dts.min.mjs` (décodeur DTS de FFmpeg, LGPL 2.1)

Seul changement : `from"mediabunny"` devient `from"./mediabunny.js"` dans les deux derniers. Garder la même version pour les trois.
