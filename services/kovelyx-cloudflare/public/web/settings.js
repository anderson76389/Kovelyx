// Page Paramètres : mêmes sections, mêmes noms et même ordre que l'application PC (docs/SETTINGS_ORGANIZATION.md).
import { AllDebrid, ApiError, browserSupport, manifests, normalizeLanguage } from "./core.js";
import { collectionsPage } from "./collections.js";
import { ENGINES } from "./player.js";
import { POSTER_SCREENS, buildBttr, parseBttr, resolvePoster } from "./posters.js";
import { BACKGROUNDS, FITS, OUTLINE_COLORS, SPEEDS, TEXT_COLORS, THEMES, SHARED, applyAppearance, palette, prefs, resetPrefs, setPref, subtitleStyle } from "./prefs.js";
import { LANGUAGE_CODES, applySubtitleStyle, argb, languageName } from "./subtitles.js";

const LANGUAGES = { "fr-FR": "Français", "en-US": "Anglais", "es-ES": "Espagnol", "de-DE": "Allemand", "it-IT": "Italien", "pt-PT": "Portugais" };
const WIDTHS = { 104: "Compact", 112: "Dense", 120: "Standard", 126: "Équilibré", 134: "Confortable", 140: "Grand" };
const RPDB = "https://api.ratingposterdb.com/t0-free-rpdb/imdb/poster-default/{imdb_id}.jpg";
const IN_APP = "Dans l’application", NOT_HERE = "Impossible dans un navigateur";
const SVG = "http://www.w3.org/2000/svg";

// Rubriques de la colonne de gauche, avec leurs groupes.
export const CATEGORIES = {
  vous: { title: "Vous", icon: "account_circle", groups: [["Vous", ["profils", "compte"]]] },
  affichage: { title: "Affichage", icon: "settings", groups: [["Affichage", ["apparence", "disposition"]]] },
  medias: { title: "Médias", icon: "tune", groups: [["Médias", ["contenu", "lecture"]]] },
  services: { title: "Services", icon: "settings", groups: [["Services", ["integrations", "suivi"]]] },
  systeme: { title: "Système", icon: "info", groups: [["Système", ["notifications", "avance"]], ["À propos", ["contributeurs", "licences"]]] },
};
// Pages : titre, description, icône, page parente. « blocked » : visible comme dans l'application, mais pas utilisable ici.
export const PAGES = {
  profils: { title: "Changer de profil", help: "Passez à un autre profil.", icon: "people", parent: "vous" },
  compte: { title: "Compte", help: "Gérez votre compte, déconnectez-vous ou supprimez-le.", icon: "account_circle", parent: "vous" },
  apparence: { title: "Apparence", help: "Ajustez la présentation de l’accueil et les préférences visuelles.", icon: "palette", parent: "affichage" },
  disposition: { title: "Disposition", help: "Organisez l’accueil, les affiches, les fiches et les flux.", icon: "grid_view", parent: "affichage" },
  contenu: { title: "Contenu et découverte", help: "Gérez les addons et sources de découverte.", icon: "explore", parent: "medias" },
  lecture: { title: "Lecture", help: "Réglez le lecteur, les sous-titres et la lecture automatique.", icon: "play_arrow", parent: "medias" },
  integrations: { title: "Services et métadonnées", help: "Connectez les services TMDB et MDBList.", icon: "link", parent: "services" },
  suivi: { title: "Suivi", help: "Trakt et Simkl.", icon: "sync", parent: "services" },
  notifications: { title: "Notifications", help: "Alertes de sortie d’épisodes.", icon: "notifications", parent: "systeme", blocked: IN_APP },
  avance: { title: "Avancé", help: "Réglez le démarrage, les profils, l’affichage et le cache.", icon: "tune", parent: "systeme" },
  contributeurs: { title: "Supporters et contributeurs", help: "Les personnes qui ont fait avancer le projet.", icon: "favorite", parent: "systeme", blocked: IN_APP },
  licences: { title: "Licences et attributions", help: "Consultez les sources de données, remerciements et licences.", icon: "info", parent: "systeme" },
  accueil: { title: "Écran d’accueil", help: "Choisissez et rangez les catalogues.", icon: "home", parent: "disposition", blocked: IN_APP },
  collections: { title: "Collections", help: "Créez et rangez vos collections.", icon: "collections_bookmark", parent: "disposition" },
  continuer: { title: "Continuer à regarder", help: "Affichez, masquez et ajustez le bandeau Continuer à regarder.", icon: "play_circle", parent: "disposition" },
  affiches: { title: "Personnalisation des affiches", help: "Choisissez la source, la taille et les écrans des affiches.", icon: "photo_library", parent: "disposition" },
  survol: { title: "Aperçu au survol", help: "Agrandit une affiche sous la souris.", icon: "mouse", parent: "disposition", blocked: IN_APP },
  flux: { title: "Présentation des flux", help: "Badges de taille et logo de l’addon.", icon: "view_stream", parent: "disposition" },
  fiches: { title: "Page de détails", help: "Réglez l’affichage des épisodes.", icon: "article", parent: "disposition" },
  addons: { title: "Addons", help: "Consultez les addons de ce profil.", icon: "extension", parent: "contenu" },
  plugins: { title: "Plugins", help: "Les plugins et CloudStream demandent l’application.", icon: "electrical_services", parent: "contenu", blocked: NOT_HERE },
  serveurs: { title: "Serveurs multimédias", help: "Jellyfin, Emby et Plex.", icon: "storage", parent: "contenu", blocked: IN_APP },
  lecteur: { title: "Lecteur et interface", help: "Lecteur par défaut, contrôles et écran de lecture.", icon: "display_settings", parent: "lecture" },
  selection: { title: "Flux et P2P", help: "Sélection du flux, sources et cache P2P.", icon: "bolt", parent: "lecture" },
  episodes: { title: "Épisodes et passages", help: "Épisode suivant, intros, résumés et génériques.", icon: "skip_next", parent: "lecture" },
  audio: { title: "Audio et vidéo", help: "Langues audio, décodeurs et sortie vidéo.", icon: "volume_up", parent: "lecture" },
  soustitres: { title: "Sous-titres", help: "Langues, synchronisation et apparence.", icon: "subtitles", parent: "lecture" },
  debrid: { title: "Services de débridage", help: "Connectez AllDebrid pour lire les liens de vos addons.", icon: "cloud", parent: "integrations" },
  tmdb: { title: "Enrichissement TMDB", help: "Langue des titres, des résumés et des images.", icon: "movie", parent: "integrations" },
  mdblist: { title: "Notes MDBList", help: "Notes et scores externes.", icon: "star", parent: "integrations", blocked: IN_APP },
};
const OLD_LINKS = { sources: "addons", services: "services", apropos: "licences" };
const plain = text => String(text || "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/’/g, "'").toLowerCase();

export async function settingsPage(asked, ctx) {
  const { h, show, session, account, failure, alive } = ctx;
  const section = PAGES[asked] || CATEGORIES[asked] ? asked : OLD_LINKS[asked] || "vous";
  if (section === "profils") { history.replaceState(null, "", "#/parametres"); await ctx.profilePage(); return; }
  let category = section; while (PAGES[category]) category = PAGES[category].parent;
  const message = h("div", { class: "retour", role: "status" });
  const say = text => message.replaceChildren(h("p", { class: "note" }, text));
  if (ctx.flash) say(ctx.flash);
  const save = async (key, payload, after) => {
    say("Enregistrement…");
    try { await account.saveSetting(session, key, payload); after?.(); if (alive()) say("Réglage enregistré sur le profil."); }
    catch (error) { if (alive()) message.replaceChildren(failure(error)); }
  };

  /* ---------- Éléments, aux mesures de l'application ---------- */
  const icon = name => {
    const svg = document.createElementNS(SVG, "svg"), use = document.createElementNS(SVG, "use");
    svg.setAttribute("aria-hidden", "true"); use.setAttribute("href", `./icones.svg#${name}`); svg.append(use); return svg;
  };
  let count = 0;
  // Petite marque des réglages qui suivent le profil sur tous les appareils.
  const texts = (title, help, change) => [h("span", { class: "r-titre" }, title, SHARED.has(change?.pref) && h("span", { class: "r-profil", "aria-hidden": "true" }, "Profil")), help && h("span", { class: "r-aide" }, help)];
  const link = id => {
    const page = PAGES[id], inside = [h("span", { class: "r-puce" }, icon(page.icon)), h("span", { class: "r-texte" }, texts(page.title, page.help))];
    return page.blocked ? h("div", { class: "r-ligne r-bloque", "aria-disabled": "true" }, inside, h("span", { class: "r-valeur" }, page.blocked))
      : h("a", { class: "r-ligne", href: `#/parametres/${id}` }, inside);
  };
  const blocked = (title, help, value = IN_APP) => h("div", { class: "r-ligne r-bloque", "aria-disabled": "true" }, h("span", { class: "r-texte" }, texts(title, help)), h("span", { class: "r-valeur" }, value));
  const info = (title, value, help, good) => h("div", { class: "r-ligne" }, h("span", { class: "r-texte" }, texts(title, help)), h("span", { class: `r-valeur${good === undefined ? "" : good ? " n0" : " n2"}` }, value));
  const action = (title, help, run, danger) => h("button", { class: `r-ligne${danger ? " r-danger" : ""}`, type: "button", onclick: run }, h("span", { class: "r-texte" }, texts(title, help)));
  const labelled = (title, help, control, change) => {
    const id = `reglage-${++count}`; control.setAttribute("id", id);
    return h("label", { class: "r-ligne", for: id }, h("span", { class: "r-texte" }, texts(title, help, change)), control);
  };
  const toggle = (title, help, value, change) => {
    const input = h("input", { type: "checkbox", role: "switch", class: "inter", "aria-label": title, onchange: () => change(input.checked) });
    input.checked = value; return labelled(title, help, input, change);
  };
  /** Ligne qui montre la valeur choisie et ouvre une fenêtre de choix, comme dans l'application. */
  const choice = (title, help, options, value, change) => {
    if (!(value in options)) options = { ...options, [value]: languageName(value) };
    const text = id => Array.isArray(options[id]) ? options[id][0] : options[id];
    const shown = h("span", { class: "r-choisi" }, text(value) ?? value);
    const row = h("button", { class: "r-ligne r-choix", type: "button", "aria-haspopup": "dialog", onclick: () => {
      const dialog = h("dialog", { class: "fenetre", "aria-label": title, onclick: event => { if (event.target === dialog) dialog.close(); }, onclose: () => { dialog.remove(); row.focus(); } }, h("h2", {}, title), help && h("p", { class: "r-aide" }, help),
        Object.keys(options).map(id => h("button", { class: "option", type: "button", "aria-pressed": String(id === String(value)), onclick: () => { value = id; shown.textContent = text(id); dialog.close(); change(id); } },
          h("span", {}, text(id), Array.isArray(options[id]) && h("small", {}, options[id][1])), id === String(value) && h("span", { class: "coche", "aria-hidden": "true" }))),
        h("div", { class: "actions" }, h("button", { class: "bouton doux", type: "button", onclick: () => dialog.close() }, "Fermer")));
      document.body.append(dialog); dialog.showModal(); dialog.querySelector("[aria-pressed=true]")?.focus();
    } }, h("span", { class: "r-texte" }, texts(title, help, change), shown));
    return row;
  };
  const slider = (title, help, { min, max, step, value, unit }, change) => {
    const shown = h("output", { class: "r-choisi" }, `${value}${unit}`);
    const input = h("input", { type: "range", min, max, step, "aria-label": title, oninput: () => { shown.textContent = `${input.value}${unit}`; }, onchange: () => change(input.value) });
    input.value = value; input.setAttribute("value", value);
    return h("div", { class: "r-ligne r-curseur" }, h("span", { class: "r-texte" }, texts(title, help)), shown, input);
  };
  const swatches = (title, colors, value, change) => {
    const row = h("div", { class: "r-couleurs", role: "group", "aria-label": title });
    const same = (a, b) => a.slice(3) === b.slice(3);
    for (const [color, name] of colors) {
      const dot = h("button", { class: "r-couleur", type: "button", "aria-label": name, "aria-pressed": String(same(color, value)), onclick: () => { for (const other of row.children) other.setAttribute("aria-pressed", String(other === dot)); change(color); } });
      dot.style.background = argb(color); row.append(dot);
    }
    return h("div", { class: "r-ligne r-curseur" }, h("span", { class: "r-texte" }, texts(title)), row);
  };
  const group = (title, ...rows) => h("section", { class: "r-section" }, title && h("h2", {}, title), h("div", { class: "r-groupe" }, rows.flat().filter(Boolean)));
  const button = (label, onclick, soft = true) => h("button", { class: `bouton${soft ? " doux" : ""}`, type: "button", onclick }, label);
  const small = text => h("p", { class: "r-note" }, text);
  const here = () => small("Ces réglages concernent seulement ce navigateur.");
  const mixed = () => small("Les réglages marqués « Profil » changent aussi dans l’application Kovelyx. Les autres restent sur cet appareil, comme dans l’application.");
  const shared = () => small("Ces réglages sont ceux du profil : les changer ici les change aussi dans l’application Kovelyx, et inversement.");
  const tag = (name, change) => Object.assign(change, { pref: name });
  const set = name => tag(name, value => setPref(name, value));
  ctx.onSync(error => { if (alive()) { if (error) message.replaceChildren(h("p", { class: "erreur", role: "alert" }, "Réglage gardé ici. Il sera envoyé à votre profil dès que le serveur répondra.")); else say("Réglage enregistré sur le profil."); } });
  const pref = (name, title, help) => toggle(title, help, prefs[name], set(name));

  /* ---------- Contenu des pages ---------- */
  const languages = Object.fromEntries(LANGUAGE_CODES.map(code => [code, languageName(code)]));
  const colorNames = ["Blanc", "Jaune", "Cyan", "Rouge", "Vert", "Violet", "Orange", "Vert foncé", "Bleu", "Noir"];
  const pages = {
    compte() {
      const line = info("Adresse e-mail", "…");
      account.me().then(me => { if (alive()) line.lastChild.textContent = me.email; }).catch(error => { if (alive()) line.lastChild.textContent = error.message; });
      return [group("Compte", line, info("Statut", "Connecté"), info("Profil", session.profile.displayName)),
        group("Session", action("Se déconnecter", "Vous serez redirigé vers l’écran de connexion.", ctx.signOut, true), blocked("Supprimer le compte", "Supprime définitivement votre compte et toutes les données associées."))];
    },
    apparence() {
      const custom = prefs.theme === "CUSTOM" || prefs.themeColors, themes = { ...THEMES, ...(custom && { CUSTOM: ["Personnalisé"] }) };
      const circles = h("div", { class: "r-themes", role: "group", "aria-label": "Thème" }, Object.entries(themes).map(([id, [title]]) => {
        const dot = h("span", { class: "r-rond" }), { accent, onAccent, gradient } = palette({ name: id, colors: prefs.themeColors });
        dot.style.background = new Set(gradient).size > 1 ? `linear-gradient(135deg,${gradient.join(",")})` : accent; dot.style.color = onAccent;
        if (id === prefs.theme) dot.append(icon("check"));
        return h("button", { type: "button", class: "r-theme", "aria-pressed": String(id === prefs.theme), onclick: () => { setPref("theme", id); applyAppearance(); void settingsPage("apparence", ctx); } }, dot, title);
      }));
      return [shared(), group("Thème", circles),
        group("Affichage", toggle("Noir AMOLED", "Utilise des fonds noirs purs pour les écrans OLED.", prefs.amoled, tag("amoled", on => { setPref("amoled", on); applyAppearance(); })))];
    },
    disposition: () => [group("Accueil", ["accueil", "collections", "continuer", "affiches", "survol"].map(link)), group("Flux", link("flux")), group("Fiches", link("fiches"))],
    suivi() {
      const trakt = session.trakt, again = flash => void settingsPage("suivi", { ...ctx, flash }), simkl = group("Simkl", blocked("Simkl"));
      if (trakt.connected) return [group("Trakt", info("Statut", "Connecté", "La lecture et les titres marqués comme vus partent aussi vers Trakt.", true), action("Se déconnecter de Trakt", null, async () => { await trakt.disconnect(); again("Trakt est déconnecté."); }, true)), simkl];
      const client = h("input", { type: "text", autocomplete: "off", required: true }), secret = h("input", { type: "password", autocomplete: "off", required: true }), result = h("div", { role: "status" });
      if (session.traktId) client.value = session.traktId;
      const form = h("form", { class: "carte r-ajout", onsubmit: async event => {
        event.preventDefault(); result.replaceChildren(h("p", { class: "attente" }, "Demande du code…"));
        const open = () => alive() && form.isConnected;
        try {
          const step = await trakt.begin(client.value.trim(), secret.value.trim(), open);
          result.replaceChildren(h("p", {}, "Ouvrez ", h("a", { href: step.url, target: "_blank", rel: "noopener noreferrer" }, step.url.replace("https://", "")), " et entrez ce code :"), h("p", { class: "r-code" }, step.code), h("p", { class: "attente" }, "En attente de votre accord…"));
          if (await step.wait()) { if (open()) again("Trakt est connecté."); }
        } catch (error) { if (open()) result.replaceChildren(failure(error)); }
      } }, h("h2", {}, "Connecter Trakt"), h("p", { class: "meta" }, "Utilisez l’application Trakt que vous avez créée pour Kovelyx (trakt.tv, Settings, Your API Apps)."),
      h("label", {}, "Identifiant client", client), h("label", {}, "Secret client", secret), h("button", { class: "bouton" }, "Obtenir un code"), result,
      h("p", { class: "meta" }, "Le secret reste dans ce navigateur et n’est envoyé qu’à Trakt. Il est effacé à la déconnexion."));
      return [form, simkl];
    },
    collections: () => collectionsPage({ h, session, account, alive, failure, group, button, toggle, choice, texts, message, say, onSaved: flash => void settingsPage("collections", { ...ctx, flash }) }),
    continuer: () => [mixed(), group("Visibilité", pref("continueWatching", "Afficher Continuer à regarder", "Afficher le bandeau Continuer à regarder sur l’écran d’accueil.")),
      group("À suivre", pref("blurNext", "Flouter le contenu non vu dans Continuer à regarder", "Floute les vignettes du prochain épisode dans Continuer à regarder pour éviter les spoilers."))],
    flux: () => [mixed(), group("Style Fusion", pref("sizeBadges", "Badges de taille", "Affiche les badges de taille de fichier dans les résultats de flux et les panneaux de source du lecteur."),
      blocked("URL de badges Fusion")), group("Affichage", pref("addonLogos", "Logo de l’addon", "Affiche le logo et le nom de l’addon à côté des sources de flux."))],
    fiches: () => [mixed(), group("Épisodes", pref("blurUnwatched", "Flouter les épisodes non vus", "Floute les vignettes d’épisodes jusqu’à leur visionnage pour éviter les spoilers."))],
    affiches: () => posterPage(),
    contenu: () => [group("Sources", ["addons", "plugins"].map(link)), group("Serveurs multimédias", link("serveurs"))],
    addons() {
      const list = h("div", { class: "r-groupe" }, h("p", { class: "r-ligne attente" }, "Vérification des addons…"));
      manifests(session).then(rows => {
        if (alive()) list.replaceChildren(...(rows.length ? rows.map(addon => info(addon.name || addon.manifest?.name || "Extension", addon.manifest ? "Disponible" : "Ne répond pas au navigateur", null, Boolean(addon.manifest)))
          : [h("p", { class: "r-ligne attente" }, "Aucun addon actif sur ce profil.")]));
      }).catch(error => { if (alive()) list.replaceChildren(failure(error)); });
      return [small("L’ajout et la suppression se font dans l’application Kovelyx."), h("section", { class: "r-section" }, h("h2", {}, "Addons"), list)];
    },
    lecture: () => [group("Réglages de lecture et de médias", ["lecteur", "selection", "episodes", "audio", "soustitres"].map(link))],
    lecteur: () => [here(), group("Lecteur",
      choice("Lecteur", null, { interne: ["Interne", "La vidéo s’ouvre dans cette page."], externe: ["Externe", "La vidéo s’ouvre dans VLC. À choisir si un fichier reste muet."] }, prefs.player, set("player")),
      choice("Moteur de lecture", null, ENGINES, prefs.engine, set("engine"))),
    group("Interface du lecteur",
      pref("loadingOverlay", "Afficher la superposition de chargement", "Afficher la superposition de chargement initiale pendant le démarrage d’un flux."),
      pref("pauseOverlay", "Informations en pause", "Afficher les informations après 5 secondes de pause."),
      pref("holdSpeed", "Maintenir pour accélérer", "Gardez le doigt ou le clic appuyé sur le lecteur pour accélérer temporairement."),
      choice("Vitesse au maintien", null, { 1.25: "1.25x", 1.5: "1.5x", 2: "2x", 2.5: "2.5x", 3: "3x", 4: "4x" }, prefs.holdValue, set("holdValue")),
      choice("Vitesse de lecture", "Vitesse au démarrage d’une vidéo.", SPEEDS, prefs.speed, set("speed")),
      choice("Format de l’image", null, FITS, prefs.fit, set("fit")))],
    selection: () => [here(), group("Lecture automatique des flux", choice("Mode de sélection du flux", null, { manuel: ["Manuel", "Vous choisissez le flux à chaque fois."], premier: ["Premier flux disponible", "Lance le premier flux qui devrait marcher dans ce navigateur."] },
      prefs.autoPlay ? "premier" : "manuel", value => setPref("autoPlay", value === "premier"))),
    group("Sélection du flux", pref("hideUnreadable", "Masquer les liens illisibles", "Cache les flux que ce navigateur ne sait pas lire. Sans effet avec le lecteur externe."),
      pref("audioFirst", "Flux dans ma langue d’abord", "Trie les flux d’après leur nom : VF, MULTI, VOSTFR.")),
    group("Streaming P2P", blocked("Activer le P2P", "Torrent, profil et cache.", NOT_HERE))],
    episodes: () => [mixed(), group("Épisode suivant",
      pref("nextEpisode", "Lecture automatique de l’épisode suivant", "Rechercher et lire automatiquement l’épisode suivant lorsque le seuil est atteint."),
      pref("bingeGroup", "Préférer le groupe binge", "Lors de la lecture automatique, préférer un flux du même groupe binge que le flux actuel."),
      slider("Pourcentage de seuil", "Afficher la carte de l’épisode suivant lorsque la lecture atteint ce pourcentage.", { min: 90, max: 100, step: 0.5, value: prefs.nextThreshold, unit: " %" }, set("nextThreshold"))),
    group("Passer les segments", pref("skipIntro", "Passer l’intro/outro/récap", "Afficher un bouton de saut lors des segments d’intro, d’outro et de récapitulatif détectés."),
      pref("autoSkip", "Passage automatique", "Passe ces segments sans attendre. Revenir en arrière permet de les regarder.")), small("Les passages viennent de TheIntroDB, un service alimenté par ses utilisateurs. Tous les épisodes n’y sont pas.")],
    audio: () => [mixed(), group("Audio",
      choice("Langue audio préférée", null, { appareil: "Langue de l’appareil", default: "Par défaut", original: "Langue originale", ...languages }, prefs.audio1, set("audio1")),
      choice("Langue audio secondaire", null, { "": "Aucune", ...languages }, prefs.audio2, set("audio2"))),
    group("Décodeurs de ce navigateur", Object.entries(browserSupport()).map(([name, ok]) => info(name, ok ? "Oui" : "Non", null, ok))),
    small("Un « non » pour le son explique une vidéo muette. Choisissez alors un autre flux, ou le lecteur externe.")],
    soustitres() {
      const sample = h("p", { class: "soustitres" }, h("span", {}, "Un exemple de sous-titre")), preview = h("div", { class: "r-apercu" }, sample);
      const style = name => tag(name, value => { setPref(name, value); applySubtitleStyle(subtitleStyle()); });
      const opacity = Math.round(parseInt(prefs.subText.slice(1, 3), 16) / 2.55);
      return [mixed(), group("Sous-titres",
        choice("Langue des sous-titres préférée", null, { aucun: "Aucun", appareil: "Langue de l’appareil", forced: "Forcé", ...languages }, prefs.sub1, set("sub1")),
        choice("Langue des sous-titres secondaire", null, { "": "Aucune", ...languages }, prefs.sub2, set("sub2")),
        toggle("Nettoyer les sous-titres pour malentendants", "Masquer les descriptions sonores et les noms des intervenants dans les sous-titres textuels.", prefs.subSdh, style("subSdh")),
        pref("subForced", "Utiliser les sous-titres forcés", "Privilégie les sous-titres forcés selon vos préférences de langue de sous-titres."),
        pref("subPreferredOnly", "Afficher uniquement les langues préférées", "N’affiche que les sous-titres correspondant à vos langues de sous-titres préférées.")),
      group("Rendu des sous-titres", preview,
        slider("Taille des sous-titres", null, { min: 6, max: 40, step: 2, value: prefs.subFont, unit: "sp" }, value => style("subFont")(Number(value))),
        slider("Décalage vertical", null, { min: 0, max: 200, step: 5, value: prefs.subBottom, unit: "" }, value => style("subBottom")(Number(value))),
        toggle("Gras", "Utilise une graisse de police plus épaisse pour les sous-titres.", prefs.subBold, style("subBold")),
        swatches("Couleur du texte", TEXT_COLORS.map((color, index) => [color, colorNames[index]]), prefs.subText, color => style("subText")(prefs.subText.slice(0, 3) + color.slice(3))),
        slider("Opacité du texte", null, { min: 0, max: 100, step: 10, value: opacity, unit: " %" }, value => style("subText")(`#${Math.round(value * 2.55).toString(16).padStart(2, "0").toUpperCase()}${prefs.subText.slice(3)}`)),
        choice("Couleur d’arrière-plan", null, BACKGROUNDS, prefs.subBackground, style("subBackground")),
        toggle("Contour", "Dessine une bordure autour du texte des sous-titres.", prefs.subOutline, style("subOutline")),
        swatches("Couleur du contour", OUTLINE_COLORS.map((color, index) => [color, ["Noir", "Blanc", "Cyan", "Rouge"][index]]), prefs.subOutlineColor, style("subOutlineColor")))];
    },
    integrations: () => [group("Services vidéo", link("debrid")), group("Fiches et notes", ["tmdb", "mdblist"].map(link))],
    debrid() {
      const connected = Boolean(ctx.debridKey());
      if (connected) new AllDebrid(ctx.debridKey()).validate().then(user => {
        if (alive() && user) say(user.isPremium ? `Abonnement AllDebrid actif${user.premiumUntil ? ` jusqu'au ${new Date(user.premiumUntil * 1000).toLocaleDateString("fr-FR")}` : ""}.` : "L'abonnement AllDebrid n'est plus actif.");
      }).catch(error => { if (alive()) message.replaceChildren(failure(error)); });
      return [here(), group("Comptes", connected ? action("AllDebrid", "Connecté. Appuyez pour déconnecter.", () => { ctx.setDebridKey(null); void settingsPage("debrid", ctx); })
        : action("AllDebrid", "Appuyez pour connecter votre abonnement.", () => body.replaceChildren(ctx.debridForm(async () => { if (alive()) await settingsPage("debrid", ctx); }, "Votre abonnement AllDebrid sert à lire les liens."))),
      blocked("Real-Debrid", "Ce service refuse les navigateurs."), blocked("Torbox", "Ce service refuse les navigateurs."))];
    },
    tmdb() {
      const options = { ...LANGUAGES }; options[session.language] ??= session.language;
      return [shared(), group("Enrichissement TMDB", info("Clé TMDB", session.tmdbKey ? "Partagée par le profil" : "Absente"),
        choice("Langue préférée", "Langue des titres, des résumés et des affiches d'origine.", options, session.language, value => save("metadata_language_v1", { language: value }, () => { session.language = normalizeLanguage(value); }))),
      !session.tmdbKey && small("Pour partager la clé : sur PC, Paramètres, TMDB, « Partager mes accès catalogues ».")];
    },
    avance: () => [group("Démarrage", blocked("Mémoriser le dernier profil", "Ouvrir le dernier profil utilisé sur cet appareil.", "Toujours actif")),
      group("Ce navigateur", action("Réinitialiser les réglages de ce navigateur", "Remet à zéro ce qui n’est pas marqué « Profil » : vitesse, format d’image, couleurs des sous-titres.", () => { resetPrefs(); applyAppearance(); say("Réglages de ce navigateur remis à zéro."); }))],
    licences() {
      const out = (href, label) => h("a", { href, target: "_blank", rel: "noopener noreferrer", class: "souligne" }, label);
      const text = (title, ...rest) => h("div", { class: "r-ligne" }, h("span", { class: "r-texte" }, h("span", { class: "r-titre" }, title), h("span", { class: "r-aide" }, rest)));
      return [group("Licence de l’app", text("Kovelyx", "Code source : ", out("https://github.com/anderson76389/Kovelyx", "Kovelyx sur GitHub"), ". Distribué sous la licence GNU General Public License v3.0."),
        text("Police JetBrains Sans", out("./lecteur/fonts/OFL.txt", "Licence SIL Open Font 1.1"), "."), text("Icônes Material Symbols", "© Google, licence Apache 2.0.")),
      group("Données et services", text("The Movie Database (TMDB)", "Ce produit utilise l'API TMDB, mais n'est ni approuvé ni certifié par TMDB.")),
      group("Licence de lecture", text("Shaka Player", "© Google, ", out("./vendor/shaka/LICENSE", "licence Apache 2.0"), "."),
        text("Mediabunny", "© Vanilagy et contributeurs, ", out("./vendor/mediabunny/LICENSE", "licence MPL 2.0"), ". Lit les pistes audio des fichiers."),
        text("FFmpeg", "Décodeurs Dolby et DTS, ", out("./vendor/mediabunny/LICENSE-ffmpeg-LGPLv2.1", "licence LGPL 2.1"), "."))];
    },
  };

  function posterPage() {
    const saved = session.posters, bttr = parseBttr(saved.pattern), draft = { ...(bttr || parseBttr(buildBttr())), custom: saved.pattern || "" };
    let source = !saved.pattern ? "tmdb" : bttr ? "bttr" : saved.pattern === RPDB ? "rpdb" : "autre";
    const all = saved.allScreens || !saved.screens?.length;
    const screens = new Set(all ? ["home", "continue_watching", "collections", "library", "search", "details"] : saved.screens);
    const options = h("div", { class: "r-groupe" }), preview = h("div", { class: "apercu" });
    const pattern = () => ({ tmdb: "", bttr: buildBttr(draft), rpdb: RPDB, autre: draft.custom.trim() })[source];
    const refresh = () => {
      const url = resolvePoster(pattern(), { id: "tt0137523", imdb: "tt0137523" }, "movie");
      const img = url && /^https:/.test(url) && h("img", { src: url, alt: "Aperçu d'une affiche" });
      if (img) img.addEventListener("error", () => preview.replaceChildren(h("p", { class: "vide" }, "Aperçu indisponible pour cette source.")));
      preview.replaceChildren(img || h("p", { class: "vide" }, "Affiches d'origine de TMDB."));
    };
    const draw = () => {
      const change = name => value => { draft[name] = value; refresh(); };
      const rows = [choice("Source des affiches", null, {
        bttr: ["Better Posters (BTTR)", "Affiches avec note et genre, en français."], tmdb: ["TMDB", "Affiches d'origine, sans ajout."],
        rpdb: ["RPDB", "Affiches avec les notes, version gratuite."], autre: ["Autre service", "Votre propre modèle d'adresse."],
      }, source, value => { source = value; draw(); })];
      if (source === "bttr") rows.push(
        toggle("Note sur l'affiche", null, draft.rating, change("rating")), toggle("Genre sur l'affiche", null, draft.genre, change("genre")),
        toggle("Qualité sur l'affiche", null, draft.quality, change("quality")), toggle("Âge conseillé sur l'affiche", null, draft.age, change("age")),
        choice("Langue des affiches", null, { fr: "Français", en: "Anglais", es: "Espagnol", de: "Allemand" }, draft.language, change("language")),
        choice("Origine de la note", null, { "": "Automatique", TM: "TMDB", IM: "IMDb", RT: "Rotten Tomatoes", TR: "Trakt" }, draft.source, change("source")));
      if (source === "autre") {
        const input = h("input", { type: "url", placeholder: "https://example.com/{imdb_id}.jpg", oninput: () => { draft.custom = input.value; }, onchange: refresh });
        input.value = draft.custom; const row = labelled("Modèle d'adresse", "Si une variable manque pour un titre, l'affiche d'origine reste utilisée.", input);
        row.classList.add("r-curseur"); rows.push(row);
      }
      options.replaceChildren(...rows); refresh();
    };
    draw();
    return [h("section", { class: "r-section" }, h("h2", {}, "Source des affiches"), h("div", { class: "deux" }, options, preview)),
      group("Où les afficher", Object.entries(POSTER_SCREENS).map(([id, label]) => toggle(label, null, screens.has(id), on => { if (on) screens.add(id); else screens.delete(id); }))),
      h("div", { class: "actions" }, button("Enregistrer", () => {
        const value = pattern();
        if (value && !/^https:\/\/\S+$/.test(value)) { message.replaceChildren(failure(new ApiError("L'adresse doit commencer par https://."))); return; }
        if (value && !screens.size) { message.replaceChildren(failure(new ApiError("Choisissez au moins un écran, ou la source TMDB."))); return; }
        const everywhere = screens.size === 6, payload = { pattern: value, screens: everywhere ? [] : [...screens].sort(), allScreens: everywhere };
        void save("visual_custom_poster_v1", payload, () => { session.posters = payload; });
      }, false)), shared(),
      group("Style de carte d’affiche", choice("Largeur de carte", null, WIDTHS[prefs.posterWidth] ? WIDTHS : { ...WIDTHS, [prefs.posterWidth]: `${prefs.posterWidth}` }, prefs.posterWidth, tag("posterWidth", value => { setPref("posterWidth", Number(value)); applyAppearance(); })))];
  }

  /* ---------- Mise en page ---------- */
  const body = h("div", { class: "r-corps" });
  const groupsOf = id => CATEGORIES[id].groups.map(([title, ids]) => group(title, ids.map(link)));
  const searchBox = back => {
    const input = h("input", { type: "search", placeholder: "Rechercher dans les paramètres", "aria-label": "Rechercher dans les paramètres", oninput: () => {
      const words = plain(input.value).split(/\s+/).filter(Boolean);
      if (!words.length) { body.replaceChildren(...back()); return; }
      const rows = searchSettings(words).map(id => link(id));
      body.replaceChildren(rows.length ? group("Résultats", rows) : h("p", { class: "vide" }, "Aucun paramètre trouvé."));
    } });
    return h("label", { class: "r-recherche" }, icon("search"), input);
  };
  const page = PAGES[section];
  const everything = h("div", { class: "r-tout" }, Object.keys(CATEGORIES).flatMap(groupsOf)); // téléphone : une seule liste, comme l'application
  const main = page
    ? [h("div", { class: "r-tete" }, h("a", { class: "r-retour", href: `#/parametres/${page.parent}`, "aria-label": "Retour" }, icon("arrow_back")), h("h1", {}, page.title)), message, body]
    : [searchBox(() => [h("div", { class: "r-une" }, groupsOf(section)), everything]), message, body];
  body.append(...(page ? (pages[section]?.() || [group(null, blocked(page.title, page.help, page.blocked))]).flat().filter(Boolean) : [h("div", { class: "r-une" }, groupsOf(section)), everything]));
  show(h("div", { class: `r-page${page ? " r-sous-page" : ""}` },
    h("nav", { class: "r-cote", "aria-label": "Catégories des paramètres" }, h("p", { class: "r-grand" }, "Paramètres"), Object.entries(CATEGORIES).map(([id, { title, icon: name }]) =>
      h("a", { href: `#/parametres/${id}`, "aria-current": id === category ? "page" : null }, h("span", { class: "r-puce" }, icon(name)), title))),
    h("div", { class: "r-colonne" }, main)));
}

// Mots cherchés dans les pages, en plus de leur titre et de leur description.
const WORDS = {
  suivi: "trakt simkl scrobble historique connexion", collections: "dossiers listes tmdb trakt addon ordre masquer epingler", compte: "adresse e-mail statut se deconnecter supprimer", apparence: "theme couleur noir amoled", continuer: "bandeau accueil", affiches: "better posters bttr rpdb tmdb note genre qualite largeur de carte taille",
  flux: "badges de taille logo", fiches: "flouter episodes non vus spoilers", lecteur: "interne externe vlc moteur shaka exoplayer chargement pause maintenir accelerer vitesse format image zoom",
  selection: "automatique premier flux manuel masquer illisibles torrent langue vf vostfr", episodes: "suivant automatique groupe binge seuil intro", audio: "langue preferee decodeurs dolby dts hevc mkv son",
  soustitres: "langue taille police couleur contour gras opacite arriere-plan decalage malentendants forces", debrid: "alldebrid real-debrid torbox compte", tmdb: "langue cle api", avance: "reinitialiser remettre a zero", licences: "a propos source shaka police",
};
export const searchSettings = words => Object.entries(PAGES).filter(([id, page]) => { const text = plain(`${page.title} ${page.help} ${WORDS[id] || ""}`); return words.every(word => text.includes(plain(word))); }).map(([id]) => id);
