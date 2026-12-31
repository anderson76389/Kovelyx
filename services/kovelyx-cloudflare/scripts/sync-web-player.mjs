#!/usr/bin/env node
/**
 * Copie la page du lecteur de l'application PC vers la version web, pour garder exactement la même interface.
 * Ne pas modifier public/web/lecteur/ à la main, sauf pont.js et adaptations.css.
 *   node scripts/sync-web-player.mjs           met la copie à jour
 *   node scripts/sync-web-player.mjs --check   échoue si la copie n'est plus à jour
 */
import {existsSync,mkdirSync,readFileSync,writeFileSync} from "node:fs";
import {dirname,join} from "node:path";
import {fileURLToPath} from "node:url";

const here=dirname(fileURLToPath(import.meta.url)),app=join(here,"../../../apps/desktop");
const page=join(app,"composeApp/src/desktopMain/resources/player-ui"),fonts=join(app,"composeApp/src/commonMain/composeResources/font");
const target=join(here,"../public/web/lecteur");

/** Remplace un texte présent un nombre exact de fois : un changement dans l'application se voit tout de suite. */
function swap(text,from,to,times=1) {
  const found=text.split(from).length-1;
  if(found!==times)throw new Error(`Lecteur PC modifié : « ${from.slice(0,60)} » trouvé ${found} fois au lieu de ${times}.`);
  return text.replaceAll(from,to);
}
const csp="default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' https: data: blob:; font-src 'self'; base-uri 'none'; form-action 'none'";
const face=(file,weight)=>`@font-face{font-family:"Nuvio JetBrains Sans";font-weight:${weight};font-display:swap;src:url(fonts/${file}.ttf)}`;

export function build() {
  const text=name=>readFileSync(join(page,name),"utf8");
  let html=text("controls.html");
  html=swap(html,'<html lang="en">','<html lang="fr">');
  html=swap(html,'<meta charset="utf-8">',`<meta charset="utf-8">\n  <meta http-equiv="Content-Security-Policy" content="${csp}">\n  <meta name="color-scheme" content="dark">\n  <title>Lecteur Kovelyx</title>`);
  html=swap(html,'focusable="false" style="position:absolute"','focusable="false" class="dessins"');
  html=swap(html,'min="0" max="200" value="100"','min="0" max="100" value="100"'); // un navigateur ne dépasse pas 100 %
  html=swap(html,'<script src="loading-indicator.js"></script>','<script src="pont.js"></script>\n  <script src="loading-indicator.js"></script>');
  html=swap(html,'<link rel="stylesheet" href="controls.css">','<link rel="stylesheet" href="controls.css">\n  <link rel="stylesheet" href="adaptations.css">');
  const css=swap(text("controls.css"),"/* __NUVIO_PLAYER_FONT_FACES__ */",[face("jetbrains_sans_regular",400),face("jetbrains_sans_semibold",600),face("jetbrains_sans_bold","700 900")].join("\n"));
  let js=swap(text("controls.js"),"const maxVolumeLevel = 2;","const maxVolumeLevel = 1;");
  js=swap(js,'"Loading subtitles..."','"Chargement des sous-titres…"');
  js=swap(js,'"Loading streams..."','"Chargement des flux…"',2);
  js=swap(js,'isFullscreen ? "Exit fullscreen" : "Enter fullscreen"','isFullscreen ? "Quitter le plein écran" : "Plein écran"');
  return {
    "controls.html":Buffer.from(html),"controls.css":Buffer.from(css),"controls.js":Buffer.from(js),"loading-indicator.js":Buffer.from(text("loading-indicator.js")),
    ...Object.fromEntries(["regular","semibold","bold"].map(weight=>[`fonts/jetbrains_sans_${weight}.ttf`,readFileSync(join(fonts,`jetbrains_sans_${weight}.ttf`))])),
    "fonts/OFL.txt":readFileSync(join(app,"iosApp/iosApp/Resources/Fonts/OFL.txt")),
  };
}
export const outdated=()=>Object.entries(build()).filter(([name,data])=>!existsSync(join(target,name))||!readFileSync(join(target,name)).equals(data)).map(([name])=>name);

if(process.argv[1]===fileURLToPath(import.meta.url)) {
  if(process.argv.includes("--check")) {
    const names=outdated();
    if(names.length){console.error(`Copie du lecteur à refaire (npm run lecteur) : ${names.join(", ")}`);process.exit(1);}
  } else for(const [name,data] of Object.entries(build())) { mkdirSync(dirname(join(target,name)),{recursive:true});writeFileSync(join(target,name),data); }
}
