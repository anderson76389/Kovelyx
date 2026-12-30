// Page Paramètres : mêmes catégories que les applications (docs/SETTINGS_ORGANIZATION.md).
import { AllDebrid, ApiError, browserSupport, manifests, normalizeLanguage } from "./core.js";
import { ENGINES } from "./player.js";
import { LANGUAGE_CODES, applySubtitleStyle, languageName } from "./subtitles.js";
import { POSTER_SCREENS, buildBttr, parseBttr, resolvePoster } from "./posters.js";

const NAME = "kovelyx.web.reglages";
const DEFAULTS = { player: "interne", engine: "auto", hideUnreadable: false, posterSize: "normale", theme: "profil", amoled: "profil",
  audio1: "appareil", audio2: "", audioFirst: true, sub1: "aucun", sub2: "", subPreferredOnly: false, subForced: false,
  subSize: "100", subColor: "#ffffff", subBackground: "transparent", subOutline: true, subBold: false, subOffset: "0", subSdh: false,
  speed: "1", fit: "contain", nextEpisode: false, autoPlay: false };
export const subtitleStyle = () => ({ size: prefs.subSize, color: prefs.subColor, background: prefs.subBackground, outline: prefs.subOutline, bold: prefs.subBold, offset: prefs.subOffset, sdh: prefs.subSdh });
export const SPEEDS = { "0.5": "0,5x", "0.75": "0,75x", "1": "Normale", "1.25": "1,25x", "1.5": "1,5x", "1.75": "1,75x", "2": "2x" };
export const FITS = { contain: "Ajuster", cover: "Zoom", fill: "Étirer" };
export const prefs = { ...DEFAULTS };
try { Object.assign(prefs, JSON.parse(localStorage.getItem(NAME) || "{}")); } catch { /* réglages illisibles : valeurs de départ */ }
export function setPref(name, value) { prefs[name] = value; localStorage.setItem(NAME, JSON.stringify(prefs)); }

// Couleurs reprises de ThemeColors.kt : accent, texte sur accent, fond.
const THEMES = {
  GOLD: ["Or", "#e8a91c", "#111", "#0f0e0b"], JADE: ["Jade", "#22d37c", "#111", "#0b0f0d"], ROSE_GOLD: ["Or rose", "#ec70a9", "#111", "#100c0f"],
  ARCTIC_BLUE: ["Bleu arctique", "#3185f5", "#fff", "#0b0e14"], GRAPHITE: ["Graphite", "#aab2be", "#111", "#0c0d0f"], CRIMSON: ["Cramoisi", "#e53935", "#fff", "#0d0d0d"],
  OCEAN: ["Océan", "#1e88e5", "#fff", "#0d0d0f"], VIOLET: ["Violet", "#8e24aa", "#fff", "#0d0d0f"], EMERALD: ["Émeraude", "#43a047", "#fff", "#0d0d0d"],
  AMBER: ["Ambre", "#fb8c00", "#111", "#0f0d0d"], ROSE: ["Rose", "#d81b60", "#fff", "#0d0d0d"], WHITE: ["Blanc", "#f5f5f5", "#111", "#0d0d0d"],
};
export function applyAppearance(profileTheme) {
  const style = document.documentElement.style;
  const theme = THEMES[prefs.theme === "profil" ? profileTheme?.name : prefs.theme];
  const amoled = prefs.amoled === "profil" ? Boolean(profileTheme?.amoled) : prefs.amoled === "oui";
  const set = (name, value) => value ? style.setProperty(name, value) : style.removeProperty(name);
  set("--lav", theme?.[1]); set("--sur", theme?.[2]); set("--bg", amoled ? "#000" : theme?.[3]);
  document.documentElement.dataset.affiches = prefs.posterSize;
  applySubtitleStyle(subtitleStyle());
}

const PAGES = {
  compte: "Compte et profils", apparence: "Apparence", affiches: "Personnalisation des affiches", sources: "Contenu et sources",
  lecture: "Lecture", soustitres: "Sous-titres et audio", services: "Services connectés", tmdb: "TMDB et langue", avance: "Avancé", apropos: "À propos",
};
const LANGUAGES = { "fr-FR": "Français", "en-US": "Anglais", "es-ES": "Espagnol", "de-DE": "Allemand", "it-IT": "Italien", "pt-PT": "Portugais" };
const RPDB = "https://api.ratingposterdb.com/t0-free-rpdb/imdb/poster-default/{imdb_id}.jpg";

export async function settingsPage(section, ctx) {
  const { h, show, session, account, failure, alive } = ctx;
  const current = PAGES[section] ? section : "compte";
  const body = h("div", { class: "reglages" });
  const add = (...nodes) => body.append(...nodes.flat().filter(Boolean));
  const message = h("div", { role: "status" });
  const say = text => message.replaceChildren(h("p", { class: "note" }, text));
  show(h("h1", {}, "Paramètres"), h("div", { class: "parametres" },
    h("nav", { "aria-label": "Catégories des paramètres" }, Object.entries(PAGES).map(([id, label]) =>
      h("a", { href: `#/parametres/${id}`, "aria-current": id === current ? "page" : null }, label))),
    h("section", {}, h("h2", {}, PAGES[current]), body, message)));

  /* Éléments de formulaire */
  let count = 0;
  const row = (title, help, control) => {
    const id = `reglage-${++count}`; control.setAttribute("id", id);
    return h("div", { class: "reglage" }, h("div", {}, h("label", { for: id }, title), help && h("p", {}, help)), control);
  };
  const toggle = (title, help, value, change) => {
    const input = h("input", { type: "checkbox", role: "switch", class: "inter", onchange: () => change(input.checked, input) });
    input.checked = value; return row(title, help, input);
  };
  const select = (title, help, options, value, change) => {
    const input = h("select", { onchange: () => change(input.value) }, Object.entries(options).map(([id, label]) => h("option", { value: id }, label)));
    input.value = value; return row(title, help, input);
  };
  const choices = (title, options, value, change) => h("fieldset", { class: "choix" }, h("legend", {}, title),
    Object.entries(options).map(([id, [label, help]]) => {
      const input = h("input", { type: "radio", name: title, value: id, onchange: () => change(id) }); input.checked = id === value;
      return h("label", {}, input, h("span", {}, h("b", {}, label), help));
    }));
  const info = (title, value) => h("div", { class: "reglage" }, h("div", {}, h("span", { class: "titre" }, title)), h("span", { class: "etat" }, value));
  const here = () => h("p", { class: "portee" }, "Ces réglages concernent seulement ce navigateur.");
  const shared = () => h("p", { class: "portee" }, "Ces réglages sont ceux du profil : les changer ici les change aussi sur vos autres appareils.");
  const button = (label, onclick, soft = true) => h("button", { class: `bouton${soft ? " doux" : ""}`, type: "button", onclick }, label);

  const save = async (key, payload, after) => {
    say("Enregistrement…");
    try { await account.saveSetting(session, key, payload); after?.(); if (alive()) say("Réglage enregistré."); }
    catch (error) { if (alive()) message.replaceChildren(failure(error)); }
  };

  const pages = {
    async compte() {
      const line = info("Compte Kovelyx", "…");
      add(line, info("Profil", session.profile.displayName), h("div", { class: "actions" }, button("Changer de profil", ctx.profilePage), button("Se déconnecter", ctx.signOut)));
      const me = await account.me(); if (alive()) line.lastChild.textContent = me.email;
    },
    apparence() {
      const change = name => value => { setPref(name, value); applyAppearance(session.theme); };
      const profileName = THEMES[session.theme?.name]?.[0];
      add(here(),
        select("Thème", "Les mêmes couleurs que dans les applications.", { profil: `Comme le profil${profileName ? ` (${profileName})` : ""}`, ...Object.fromEntries(Object.entries(THEMES).map(([id, [label]]) => [id, label])) }, prefs.theme, change("theme")),
        select("Noir AMOLED", "Utilise un fond noir pur pour les écrans OLED.", { profil: "Comme le profil", oui: "Activé", non: "Désactivé" }, prefs.amoled, change("amoled")),
        select("Taille des affiches", null, { petite: "Petite", normale: "Normale", grande: "Grande" }, prefs.posterSize, change("posterSize")));
    },
    affiches() {
      const saved = session.posters;
      const bttr = parseBttr(saved.pattern);
      const draft = { ...(bttr || parseBttr(buildBttr())), custom: saved.pattern || "" };
      let source = !saved.pattern ? "tmdb" : bttr ? "bttr" : saved.pattern === RPDB ? "rpdb" : "autre";
      const all = saved.allScreens || !saved.screens?.length;
      const screens = new Set(all ? ["home", "continue_watching", "collections", "library", "search", "details"] : saved.screens);
      const options = h("div", {}), preview = h("div", { class: "apercu" });
      const pattern = () => ({ tmdb: "", bttr: buildBttr(draft), rpdb: RPDB, autre: draft.custom.trim() })[source];
      const refresh = () => {
        const url = resolvePoster(pattern(), { id: "tt0137523", imdb: "tt0137523" }, "movie");
        const img = url && /^https:/.test(url) && h("img", { src: url, alt: "Aperçu d'une affiche" });
        if (img) img.addEventListener("error", () => preview.replaceChildren(h("p", { class: "vide" }, "Aperçu indisponible pour cette source.")));
        preview.replaceChildren(img || h("p", { class: "vide" }, "Affiches d'origine de TMDB."));
      };
      const drawOptions = () => {
        const set = name => value => { draft[name] = value; refresh(); };
        if (source === "bttr") options.replaceChildren(
          toggle("Note sur l'affiche", null, draft.rating, set("rating")), toggle("Genre sur l'affiche", null, draft.genre, set("genre")),
          toggle("Qualité sur l'affiche", null, draft.quality, set("quality")), toggle("Âge conseillé sur l'affiche", null, draft.age, set("age")),
          select("Langue des affiches", null, { fr: "Français", en: "Anglais", es: "Espagnol", de: "Allemand" }, draft.language, set("language")),
          select("Origine de la note", null, { "": "Automatique", TM: "TMDB", IM: "IMDb", RT: "Rotten Tomatoes", TR: "Trakt" }, draft.source, set("source")));
        else if (source === "autre") {
          const input = h("input", { type: "url", placeholder: "https://example.com/{imdb_id}.jpg", oninput: () => { draft.custom = input.value; } });
          input.value = draft.custom; input.addEventListener("change", refresh);
          options.replaceChildren(row("Modèle d'adresse", "Si une variable manque pour un titre, l'affiche d'origine reste utilisée.", input));
        } else options.replaceChildren();
        refresh();
      };
      add(shared(), choices("Source des affiches", {
        bttr: ["Better Posters (BTTR)", "Affiches avec note et genre, en français."], tmdb: ["TMDB", "Affiches d'origine, sans ajout."],
        rpdb: ["RPDB", "Affiches avec les notes, version gratuite."], autre: ["Autre service", "Votre propre modèle d'adresse."],
      }, source, value => { source = value; drawOptions(); }), h("div", { class: "deux" }, options, preview),
      h("h3", {}, "Où les afficher"), Object.entries(POSTER_SCREENS).map(([id, label]) =>
        toggle(label, null, screens.has(id), on => { if (on) screens.add(id); else screens.delete(id); })),
      h("div", { class: "actions" }, button("Enregistrer", () => {
        const value = pattern();
        if (value && !/^https:\/\/\S+$/.test(value)) { message.replaceChildren(failure(new ApiError("L'adresse doit commencer par https://."))); return; }
        if (value && !screens.size) { message.replaceChildren(failure(new ApiError("Choisissez au moins un écran, ou la source TMDB."))); return; }
        const everywhere = screens.size === 6;
        const payload = { pattern: value, screens: everywhere ? [] : [...screens].sort(), allScreens: everywhere };
        save("visual_custom_poster_v1", payload, () => { session.posters = payload; });
      }, false)));
      drawOptions();
    },
    async sources() {
      const list = h("ul", { class: "lignes" }, h("li", { class: "attente" }, "Vérification des extensions…"));
      add(h("p", { class: "portee" }, "L'ajout et la suppression se font dans l'application Kovelyx."), h("h3", {}, "Extensions par lien"), list);
      const rows = await manifests(session); if (!alive()) return;
      list.replaceChildren(...(rows.length ? rows.map(addon => h("li", { class: "ligne" }, h("span", {}, addon.name || addon.manifest?.name || "Extension"),
        h("span", { class: `etat ${addon.manifest ? "n0" : "n2"}` }, addon.manifest ? "Disponible" : "Ne répond pas au navigateur"))) : [h("li", { class: "vide" }, "Aucune extension active sur ce profil.")]));
      add(h("p", { class: "meta" }, "Les extensions CloudStream et les plugins ne marchent pas dans un navigateur."));
    },
    lecture() {
      add(here(),
        choices("Lecteur", { interne: ["Interne", "La vidéo s'ouvre dans cette page."], externe: ["Externe", "La vidéo s'ouvre dans VLC. À choisir pour les sons DTS et Dolby."] }, prefs.player, value => setPref("player", value)),
        choices("Moteur de lecture", ENGINES, prefs.engine, value => setPref("engine", value)),
        toggle("Masquer les liens illisibles", "Cache les liens que ce navigateur ne sait pas lire. Sans effet avec le lecteur externe.", prefs.hideUnreadable, value => setPref("hideUnreadable", value)),
        select("Vitesse de lecture", null, SPEEDS, prefs.speed, value => setPref("speed", value)),
        select("Format de l'image", null, FITS, prefs.fit, value => setPref("fit", value)),
        toggle("Lancer le premier lien compatible", "Démarre la vidéo sans choisir de lien, si un lien devrait marcher ici.", prefs.autoPlay, value => setPref("autoPlay", value)),
        toggle("Lecture automatique de l'épisode suivant", "Cherche et lance l'épisode suivant à la fin de la vidéo.", prefs.nextEpisode, value => setPref("nextEpisode", value)));
    },
    soustitres() {
      const languages = Object.fromEntries(LANGUAGE_CODES.map(code => [code, languageName(code)]));
      const sample = h("p", { class: "exemple" }, "Exemple de sous-titre");
      const draw = () => {
        const style = subtitleStyle(), css = sample.style;
        css.fontSize = `${style.size * 0.22}px`; css.color = style.color; css.fontWeight = style.bold ? 700 : 400;
        css.backgroundColor = style.background; css.textShadow = style.outline ? "0 0 3px #000,1px 1px 2px #000,-1px -1px 2px #000" : "none";
      };
      const change = name => value => { setPref(name, value); applySubtitleStyle(subtitleStyle()); draw(); };
      add(here(), h("h3", {}, "Audio"),
        select("Langue audio préférée", null, { appareil: "Langue de l'appareil", ...languages }, prefs.audio1, change("audio1")),
        select("Langue audio secondaire", null, { "": "Aucune", ...languages }, prefs.audio2, change("audio2")),
        toggle("Liens dans ma langue d'abord", "Trie les liens d'après leur nom : VF, MULTI, VOSTFR. Souvent le seul moyen de choisir la langue dans un navigateur.", prefs.audioFirst, change("audioFirst")),
        h("h3", {}, "Sous-titres"),
        select("Langue des sous-titres préférée", "Les sous-titres de cette langue s'affichent tout seuls au démarrage.", { aucun: "Aucun", appareil: "Langue de l'appareil", ...languages }, prefs.sub1, change("sub1")),
        select("Langue des sous-titres secondaire", null, { "": "Aucune", ...languages }, prefs.sub2, change("sub2")),
        toggle("Utiliser les sous-titres forcés", "Privilégie les sous-titres forcés quand la vidéo en contient.", prefs.subForced, change("subForced")),
        toggle("Afficher uniquement les langues préférées", "N'affiche que les sous-titres correspondant à vos langues.", prefs.subPreferredOnly, change("subPreferredOnly")),
        toggle("Nettoyer les sous-titres pour malentendants", "Masque les descriptions sonores et les noms des personnages.", prefs.subSdh, change("subSdh")),
        h("h3", {}, "Style"), sample,
        select("Taille des sous-titres", null, { 60: "Très petite", 80: "Petite", 100: "Normale", 130: "Grande", 170: "Très grande" }, prefs.subSize, change("subSize")),
        select("Couleur du texte", null, { "#ffffff": "Blanc", "#ffd700": "Jaune", "#00e5ff": "Cyan", "#ff5c5c": "Rouge", "#00ff88": "Vert", "#f97316": "Orange" }, prefs.subColor, change("subColor")),
        select("Couleur d'arrière-plan", null, { transparent: "Transparent", "rgba(0,0,0,.55)": "Noir léger", "rgba(0,0,0,.85)": "Noir" }, prefs.subBackground, change("subBackground")),
        select("Décalage vertical", null, { 0: "En bas", 1: "Un peu plus haut", 3: "Plus haut" }, prefs.subOffset, change("subOffset")),
        toggle("Contour", "Dessine une bordure autour du texte.", prefs.subOutline, change("subOutline")),
        toggle("Gras", null, prefs.subBold, change("subBold")));
      draw();
    },
    services() {
      const draw = () => {
        const connected = Boolean(ctx.debridKey());
        body.replaceChildren(here(), h("div", { class: "reglage" }, h("div", {}, h("span", { class: "titre" }, "AllDebrid"), h("p", {}, connected ? "Connecté." : "Lit les liens des extensions avec votre abonnement.")),
          connected ? button("Déconnecter", () => { ctx.setDebridKey(null); draw(); }) : button("Connecter", () => body.replaceChildren(ctx.debridForm(async () => { if (alive()) draw(); }, "Votre abonnement AllDebrid sert à lire les liens.")))),
        info("Real-Debrid", "Pas encore sur le web"), info("Torbox", "Pas encore sur le web"));
      };
      draw();
      const key = ctx.debridKey();
      if (key) new AllDebrid(key).validate().then(user => {
        if (alive() && user) say(user.isPremium ? `Abonnement AllDebrid actif${user.premiumUntil ? ` jusqu'au ${new Date(user.premiumUntil * 1000).toLocaleDateString("fr-FR")}` : ""}.` : "L'abonnement AllDebrid n'est plus actif.");
      }).catch(error => { if (alive()) message.replaceChildren(failure(error)); });
    },
    tmdb() {
      const options = { ...LANGUAGES }; options[session.language] ??= session.language;
      add(shared(), info("Clé TMDB", session.tmdbKey ? "Partagée par le profil" : "Absente"),
        select("Langue préférée", "Langue des titres, des résumés et des affiches d'origine.", options, session.language, value =>
          save("metadata_language_v1", { language: value }, () => { session.language = normalizeLanguage(value); })));
      if (!session.tmdbKey) add(h("p", { class: "meta" }, "Pour la partager : sur PC, Paramètres, TMDB, « Partager mes accès catalogues »."));
    },
    avance() {
      add(h("p", { class: "portee" }, "Ce que ce navigateur annonce savoir lire. Un « non » pour le son explique une vidéo muette."),
        Object.entries(browserSupport()).map(([name, ok]) => h("div", { class: "reglage" }, h("span", { class: "titre" }, name), h("span", { class: `etat ${ok ? "n0" : "n2"}` }, ok ? "Oui" : "Non"))),
        h("div", { class: "actions" }, button("Remettre les réglages de ce navigateur à zéro", () => {
          localStorage.removeItem(NAME); Object.assign(prefs, DEFAULTS); applyAppearance(session.theme); say("Réglages de ce navigateur remis à zéro.");
        })));
    },
    apropos() {
      const link = (href, label) => h("a", { href, target: "_blank", rel: "noopener noreferrer", class: "souligne" }, label);
      add(h("p", {}, "Kovelyx Web est un essai. Il lit votre compte Kovelyx et y enregistre votre progression, comme les applications."),
        h("p", {}, "Code source : ", link("https://github.com/anderson76389/Kovelyx", "Kovelyx sur GitHub"), ", licence GPL-3.0."),
        h("p", {}, "Shaka Player, © Google : ", link("./vendor/shaka/LICENSE", "licence Apache 2.0"), "."),
        h("p", {}, "Ce produit utilise l'API TMDB, mais n'est ni approuvé ni certifié par TMDB."));
    },
  };
  await pages[current]();
}
