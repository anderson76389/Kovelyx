import {
  Account, AllDebrid, ApiError, compatibility, details, episodes, folderSources, loadSource, search, streamName, streams,
} from "./core.js";
import { adaptive, externalLink, start } from "./player.js";
import { posterFor } from "./posters.js";
import { applyAppearance, prefs, settingsPage } from "./settings.js";

const vue = document.getElementById("vue");
const barre = document.getElementById("barre");
const TOKEN = "kovelyx.web.session", DEBRID = "kovelyx.web.alldebrid", PROFILE = "kovelyx.web.profil";
const stored = name => sessionStorage.getItem(name) ?? localStorage.getItem(name);
const keepSignedIn = () => localStorage.getItem(TOKEN) !== null;
function store(name, value, durable) {
  sessionStorage.removeItem(name); localStorage.removeItem(name);
  if (value) (durable ? localStorage : sessionStorage).setItem(name, value);
}

let account = null, session = null, profiles = [];
let turn = 0; // Une réponse arrivée après un changement de page est ignorée.

/** Construit un élément. Tout texte passe par textContent : jamais de HTML venant du réseau. */
function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key === "class") node.className = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.flat().filter(child => child !== null && child !== undefined && child !== false));
  return node;
}
let stopPlayer = null;
const show = (...nodes) => { stopPlayer?.(); stopPlayer = null; vue.replaceChildren(...nodes); };
const wait = text => h("p", { class: "attente", role: "status" }, text);
const failure = error => h("p", { class: "erreur", role: "alert" }, error instanceof ApiError ? error.message : "Une erreur inattendue est survenue. Rechargez la page.");
function expired(error) {
  if (error.status !== 401) return false;
  forget(); signInPage("Votre session a expiré. Reconnectez-vous."); return true;
}
/** Affiche, puis image d'origine si le service d'affiches n'a pas ce titre, puis texte. */
const picture = (url, fallback, original) => {
  if (!url || !/^(https|blob):/.test(url)) return h("span", { class: "sansimage" }, fallback);
  const img = h("img", { src: url, alt: "", loading: "lazy", decoding: "async" });
  img.addEventListener("error", () => img.replaceWith(picture(original !== url && original, fallback)), { once: true });
  return img;
};

/* ---------- Connexion ---------- */
function forget() {
  for (const name of [TOKEN, DEBRID, PROFILE]) store(name, null);
  account = session = null; profiles = []; applyAppearance(null);
  history.replaceState(null, "", location.pathname);
}
async function signOut() { const old = account; forget(); signInPage(); await old?.signOut(); }

function signInPage(message) {
  turn++; barre.hidden = true;
  const status = h("div", {}, message && h("p", { class: "erreur", role: "alert" }, message));
  const email = h("input", { type: "email", name: "email", autocomplete: "username", required: true });
  const password = h("input", { type: "password", name: "password", autocomplete: "current-password", required: true });
  const keep = h("input", { type: "checkbox" });
  const button = h("button", { class: "bouton", type: "submit" }, "Se connecter");
  show(h("form", { class: "carte", onsubmit: async event => {
    event.preventDefault(); button.disabled = true; status.replaceChildren(wait("Connexion…"));
    try {
      account = await Account.signIn(email.value, password.value);
      store(TOKEN, account.token, keep.checked);
      await profilePage();
    } catch (error) {
      status.replaceChildren(h("p", { class: "erreur", role: "alert" }, error.status === 401 ? "Adresse ou mot de passe incorrect." : failure(error).textContent));
      button.disabled = false;
    }
  } },
  h("img", { src: "./wordmark.svg", alt: "Kovelyx" }),
  h("label", {}, "Adresse e-mail", email), h("label", {}, "Mot de passe", password),
  h("label", {}, keep, " Rester connecté sur ce navigateur"), button, status));
}

/* ---------- Profils ---------- */
async function profilePage() {
  const mine = ++turn; barre.hidden = true; show(wait("Chargement des profils…"));
  store(PROFILE, null);
  try { profiles = await account.profiles(); } catch (error) { if (!expired(error)) show(failure(error)); return; }
  if (mine !== turn) return;
  const status = h("div", {});
  show(h("section", { class: "profils" }, h("h1", {}, "Qui regarde ?"),
    h("ul", {}, profiles.map(profile => {
      const face = h("span", { class: "rond" }, profile.displayName.slice(0, 1).toUpperCase());
      if (profile.avatarPath) account.image(profile.id, "avatar").then(url => {
        if (url) face.replaceWith(h("img", { class: "rond", src: url, alt: "" }));
      }).catch(() => {});
      return h("li", {}, h("button", { class: "profil", onclick: () => profile.pinEnabled ? pinForm(profile, status) : openProfile(profile) },
        face, profile.displayName));
    })), status, h("button", { class: "lien", onclick: signOut }, "Se déconnecter")));
}
function pinForm(profile, status) {
  const pin = h("input", { type: "password", inputmode: "numeric", autocomplete: "off", maxlength: "8", pattern: "[0-9]{4,8}", required: true });
  const result = h("div", {});
  status.replaceChildren(h("form", { class: "carte", onsubmit: async event => {
    event.preventDefault(); result.replaceChildren(wait("Vérification…"));
    try {
      const answer = await account.verifyPin(profile.id, pin.value);
      if (answer.unlocked) { await openProfile(profile); return; }
      result.replaceChildren(failure(new ApiError(answer.retryAfterSeconds ? `Trop d'essais. Réessayez dans ${answer.retryAfterSeconds} secondes.` : "Code incorrect.")));
      pin.value = "";
    } catch (error) { if (!expired(error)) result.replaceChildren(failure(error)); }
  } }, h("label", {}, `Code PIN de ${profile.displayName}`, pin), h("button", { class: "bouton" }, "Ouvrir"), result));
  pin.focus();
}
async function openProfile(profile) {
  const mine = ++turn; show(wait("Chargement de vos collections…"));
  try {
    const data = await account.profileData(profile.id);
    if (mine !== turn) return;
    session = { ...data, profile };
    // Un profil protégé redemande son code à chaque ouverture de la page.
    store(PROFILE, profile.pinEnabled ? null : profile.id, keepSignedIn());
    applyAppearance(session.theme); header();
    if (location.hash.length > 1) await route(); else location.hash = "#/";
  } catch (error) {
    if (mine === turn && !expired(error)) show(failure(error), h("button", { class: "bouton doux", onclick: profilePage }, "Retour aux profils"));
  }
}
function header() {
  const input = h("input", { type: "search", placeholder: "Rechercher un film, une série", "aria-label": "Rechercher" });
  barre.replaceChildren(
    h("a", { href: "#/" }, h("img", { src: "./wordmark.svg", alt: "Kovelyx, accueil" })),
    h("form", { role: "search", onsubmit: event => { event.preventDefault(); if (input.value.trim()) location.hash = `#/recherche/${encodeURIComponent(input.value.trim())}`; } }, input),
    h("button", { class: "lien", onclick: () => { location.hash = "#/cloud"; } }, "Mon AllDebrid"),
    h("button", { class: "lien", onclick: () => { location.hash = "#/parametres/compte"; } }, "Paramètres"),
    h("button", { class: "lien", onclick: profilePage }, `Profil : ${session.profile.displayName}`));
  barre.hidden = false;
}

/* ---------- Navigation ---------- */
async function route() {
  if (!session) return;
  const mine = ++turn, alive = () => mine === turn;
  const [page, ...args] = location.hash.slice(2).split("/").map(part => { try { return decodeURIComponent(part); } catch { return ""; } });
  window.scrollTo(0, 0);
  try {
    if (page === "dossier") await folderPage(args[0], args[1], alive);
    else if (page === "titre") await titlePage(args[0], args[1], alive);
    else if (page === "episode") await episodePage(...args, alive);
    else if (page === "recherche") await searchPage(args[0], alive);
    else if (page === "cloud") await cloudPage(alive);
    else if (page === "parametres") await settingsPage(args[0], {
      h, show, session, account, failure, alive, profilePage, signOut, debridForm,
      debridKey: () => stored(DEBRID), setDebridKey: value => store(DEBRID, value, keepSignedIn()),
    });
    else homePage();
  } catch (error) { if (alive() && !expired(error)) show(failure(error)); }
}
addEventListener("hashchange", route);

const titleTile = (item, screen) => h("a", { class: "tuile", href: `#/titre/${item.type}/${encodeURIComponent(item.tmdbId ? `tmdb:${item.tmdbId}` : item.id)}` },
  h("span", { class: "cadre" }, picture(posterFor(session.posters, screen, item), item.name, item.poster)), item.name, h("small", {}, item.date.slice(0, 4)));

function homePage() {
  if (!session.collections.length) {
    show(h("h1", {}, "Aucune collection"), h("p", { class: "vide" }, "Ce profil n'a pas encore de collection synchronisée. Ouvrez-le une fois dans Kovelyx, ou publiez-le depuis Ma-Collection."));
    return;
  }
  show(...session.collections.map(collection => h("section", { class: "rangee" }, h("h2", {}, collection.title),
    h("div", { class: "defile" }, collection.folders.map(folder => {
      const shape = { landscape: "large", wide: "large", square: "square" }[folder.tileShape?.toLowerCase()] || "";
      return h("a", { class: `tuile ${shape}`, "aria-label": folder.title, href: `#/dossier/${encodeURIComponent(collection.id)}/${encodeURIComponent(folder.id)}` },
        h("span", { class: "cadre" }, picture(folder.coverImageUrl, folder.coverEmoji || folder.title)), !folder.hideTitle && folder.title);
    })))));
}

async function folderPage(collectionId, folderId, alive) {
  const folder = session.collections.find(c => c.id === collectionId)?.folders.find(f => f.id === folderId);
  if (!folder) { show(failure(new ApiError("Ce dossier n'existe plus."))); return; }
  const sources = folderSources(folder), body = h("div", {});
  let current = 0;
  const tabs = h("div", { class: "onglets" }, sources.length > 1 ? sources.map((source, index) =>
    h("button", { "aria-pressed": String(index === 0), onclick: () => open(index) }, source.title || `Liste ${index + 1}`)) : []);
  show(h("h1", {}, folder.title), tabs, body);
  async function open(index) {
    const mine = ++current;
    [...tabs.children].forEach((tab, i) => tab.setAttribute("aria-pressed", String(i === index)));
    const grid = h("div", { class: "grille" }), foot = h("div", { class: "actions" });
    body.replaceChildren(grid, foot);
    const load = async page => {
      foot.replaceChildren(wait("Chargement…"));
      try {
        const result = await loadSource(session, sources[index], page);
        if (!alive() || mine !== current) return;
        grid.append(...result.items.map(item => titleTile(item, "collections")));
        foot.replaceChildren(...(result.next ? [h("button", { class: "bouton doux", onclick: () => load(result.next) }, "Afficher la suite")]
          : grid.children.length ? [] : [h("p", { class: "vide" }, "Cette liste est vide.")]));
      } catch (error) { if (alive() && mine === current) foot.replaceChildren(failure(error)); }
    };
    await load(1);
  }
  if (sources.length) await open(0); else body.append(h("p", { class: "vide" }, "Ce dossier ne contient aucune liste."));
}

async function searchPage(text, alive) {
  show(wait("Recherche…"));
  const items = await search(session, text);
  if (alive()) show(h("h1", {}, `Résultats pour « ${text} »`), items.length ? h("div", { class: "grille" }, items.map(item => titleTile(item, "search"))) : h("p", { class: "vide" }, "Aucun titre trouvé."));
}

const reference = (type, id) => /^tmdb:\d+$/.test(id) ? { type, tmdbId: Number(id.slice(5)) } : { type, id };
async function titlePage(type, id, alive) {
  show(wait("Chargement de la fiche…"));
  const item = await details(session, reference(type, id));
  if (!alive()) return;
  const body = h("section", {});
  show(h("section", { class: "fiche" }, h("div", { class: "affiche" }, picture(posterFor(session.posters, "details", item), item.name, item.poster)),
    h("div", {}, h("h1", {}, item.name),
      h("p", { class: "meta" }, [item.year, item.runtime && `${item.runtime} min`, item.rating ? `${item.rating.toFixed(1).replace(".", ",")} / 10` : null, item.genres.join(", ")].filter(Boolean).join(" · ")),
      h("p", {}, item.overview || "Pas de résumé en français."))), body);
  if (item.type === "movie") { await listStreams(body, item, null, alive); return; }
  const list = h("ul", { class: "lignes" });
  const tabs = h("div", { class: "onglets" }, item.seasons.map(season => h("button", { onclick: () => open(season.number) }, season.name)));
  body.append(h("h2", {}, "Épisodes"), tabs, list);
  let current = 0;
  async function open(number) {
    const mine = ++current;
    [...tabs.children].forEach((tab, i) => tab.setAttribute("aria-pressed", String(item.seasons[i].number === number)));
    list.replaceChildren(h("li", {}, wait("Chargement…")));
    try {
      const rows = await episodes(session, item.tmdbId, number);
      if (!alive() || mine !== current) return;
      list.replaceChildren(...rows.map(e => h("li", {}, h("button", { class: "ligne", onclick: () => {
        location.hash = `#/episode/${item.tmdbId}/${e.season}/${e.number}`;
      } }, h("span", {}, `${e.number}. ${e.name}`), h("span", { class: "etat" }, e.date && new Date(e.date).toLocaleDateString("fr-FR"))))));
    } catch (error) { if (alive() && mine === current) list.replaceChildren(h("li", {}, failure(error))); }
  }
  const first = item.seasons.find(season => season.number > 0) || item.seasons[0];
  if (first) await open(first.number);
}
async function episodePage(tmdbId, season, number, alive) {
  show(wait("Chargement de l'épisode…"));
  const item = await details(session, { type: "series", tmdbId: Number(tmdbId) });
  if (!alive()) return;
  const body = h("section", {});
  show(h("h1", {}, `${item.name}, saison ${season}, épisode ${number}`),
    h("p", {}, h("a", { class: "bouton doux", href: `#/titre/series/tmdb:${item.tmdbId}` }, "Tous les épisodes")), body);
  await listStreams(body, item, { season, number }, alive);
}

/* ---------- Liens et lecture ---------- */
function streamFit(stream) {
  // Une page web ne peut pas envoyer les en-têtes que ces liens exigent.
  if (stream.behaviorHints?.proxyHeaders?.request) return { level: 2, label: "Illisible ici : réservé à l'application" };
  if (stream.url && adaptive(stream.url)) return { level: 1, label: "À essayer" };
  return compatibility(`${streamName(stream)}\n${stream.name || ""} ${stream.title || stream.description || ""}`);
}
async function listStreams(body, item, episode, alive) {
  if (!item.imdbId) { body.append(failure(new ApiError("Ce titre n'a pas d'identifiant IMDb : les extensions ne peuvent pas le chercher."))); return; }
  if (!session.addons.length) { body.append(h("h2", {}, "Regarder"), h("p", { class: "vide" }, "Aucune extension par lien n'est active sur ce profil.")); return; }
  const id = episode ? `${item.imdbId}:${Number(episode.season)}:${Number(episode.number)}` : item.imdbId;
  const status = h("div", {}, wait("Recherche des liens…")), list = h("ul", { class: "lignes" }), errors = h("div", {}), hidden = h("p", { class: "vide" });
  body.append(h("h2", {}, "Regarder"), status, list, hidden, errors);
  const found = [];
  await streams(session, item.type, id, result => {
    if (!alive()) return;
    if (result.error) { errors.append(h("p", { class: "vide" }, `${result.addon} : ${result.error}`)); return; }
    for (const stream of result.streams) found.push({ stream, addon: result.addon, order: found.length, fit: streamFit(stream) });
    found.sort((a, b) => a.fit.level - b.fit.level || a.order - b.order);
    const visible = prefs.hideUnreadable && prefs.player === "interne" ? found.filter(entry => entry.fit.level < 2) : found;
    hidden.textContent = visible.length < found.length ? `Liens illisibles masqués : ${found.length - visible.length}. Vous pouvez les afficher dans Paramètres, Lecture.` : "";
    list.replaceChildren(...visible.slice(0, 60).map(({ stream, addon, fit }) => h("li", {}, h("button", { class: "ligne", onclick: () => play(item, stream, episode) },
      h("span", {}, [stream.name, stream.title || stream.description].filter(Boolean).join("\n") || addon), h("span", { class: `etat n${fit.level}` }, fit.label)))));
  });
  if (alive()) status.replaceChildren(found.length ? "" : h("p", { class: "vide" }, "Aucun lien trouvé."));
}

async function play(item, stream, episode) {
  const mine = ++turn;
  if (stream.url) { playerPage(item.name, { url: stream.url, name: streamName(stream) }); return; }
  const key = stored(DEBRID);
  if (!key) { show(debridForm(() => play(item, stream, episode), "Ce lien passe par votre compte AllDebrid.")); return; }
  show(wait("Préparation du lien chez AllDebrid…"));
  try {
    const file = await new AllDebrid(key).resolve(stream, episode);
    if (mine === turn) playerPage(item.name, file);
  } catch (error) { if (mine === turn) show(failure(error), h("button", { class: "bouton doux", onclick: route }, "Retour aux liens")); }
}

function playerPage(title, file, engine = prefs.engine) {
  turn++;
  const secure = file.url.startsWith("https://"), external = prefs.player === "externe";
  const note = h("div", { role: "status" });
  const warn = text => note.replaceChildren(h("p", { class: "note" }, text));
  const copy = h("button", { class: "bouton doux", onclick: async () => {
    try { await navigator.clipboard.writeText(file.url); copy.textContent = "Lien copié"; } catch { copy.textContent = "Copie refusée par le navigateur"; }
  } }, "Copier le lien");
  const vlc = h("button", { class: `bouton${external ? "" : " doux"}`, onclick: () => {
    const target = externalLink(title, file.url);
    if (target.href) { location.href = target.href; return; }
    const url = URL.createObjectURL(new Blob([target.file], { type: "audio/x-mpegurl" }));
    h("a", { href: url, download: "kovelyx.m3u" }).click(); setTimeout(() => URL.revokeObjectURL(url), 1000);
  } }, "Ouvrir dans VLC");
  const back = h("button", { class: `bouton${external ? " doux" : ""}`, onclick: route }, "Retour");
  const name = h("p", { class: "vide" }, file.name.split("\n")[0]);
  if (external) {
    show(h("section", { class: "lecteur" }, h("h1", {}, title), h("p", { class: "note" }, "Lecteur externe : VLC doit être installé sur cet appareil. Sur ordinateur, ouvrez le petit fichier téléchargé."),
      h("div", { class: "actions" }, vlc, copy, back), name));
    return;
  }
  const video = h("video", { controls: true, autoplay: true, playsinline: true });
  // Certains navigateurs lisent l'image et ignorent en silence un son qu'ils ne connaissent pas.
  video.addEventListener("timeupdate", function check() {
    if (video.currentTime < 4) return;
    video.removeEventListener("timeupdate", check);
    if (video.webkitAudioDecodedByteCount === 0) warn("Le son de ce fichier ne semble pas lisible par ce navigateur. Essayez un autre lien, ou ouvrez-le dans VLC.");
  });
  const used = h("span", { class: "etat" });
  const change = h("button", { class: "bouton doux" }, "Changer de moteur");
  show(h("section", { class: "lecteur" }, h("h1", {}, title), video, note, h("div", { class: "actions" }, back, vlc, copy, change, used), name));
  if (!secure) { warn("Ce lien n'est pas sécurisé (http) : le navigateur le bloque. Ouvrez-le dans VLC."); return; }
  start(video, file.url, engine, {}, () => warn("Ce navigateur ne peut pas lire ce fichier. Essayez un autre lien, ou ouvrez-le dans VLC.")).then(result => {
    if (!video.isConnected) { result.stop(); return; }
    stopPlayer = result.stop;
    used.textContent = `Moteur : ${result.engine === "shaka" ? "Shaka Player" : "navigateur"}`;
    if (result.fallback) warn("Shaka Player n'a pas pu ouvrir ce fichier. Le lecteur du navigateur a pris le relais.");
    change.addEventListener("click", () => playerPage(title, file, result.engine === "shaka" ? "navigateur" : "shaka"));
  });
}

/* ---------- AllDebrid ---------- */
function debridForm(done, reason) {
  const key = h("input", { type: "password", autocomplete: "off", required: true }), result = h("div", {});
  return h("form", { class: "carte", onsubmit: async event => {
    event.preventDefault(); result.replaceChildren(wait("Vérification…"));
    try {
      const value = key.value.trim(), user = await new AllDebrid(value).validate();
      if (!user?.isPremium) throw new ApiError("Ce compte AllDebrid n'a pas d'abonnement actif.");
      store(DEBRID, value, keepSignedIn()); await done();
    } catch (error) { result.replaceChildren(failure(error)); }
  } }, h("h2", {}, "Connecter AllDebrid"), h("p", { class: "meta" }, reason),
  h("label", {}, "Clé API AllDebrid", key), h("button", { class: "bouton" }, "Connecter"), result,
  h("p", { class: "meta" }, "La clé reste dans ce navigateur et n'est envoyée qu'à AllDebrid. Real-Debrid et Torbox ne sont pas encore disponibles sur le web."));
}
async function cloudPage(alive) {
  const key = stored(DEBRID);
  if (!key) { show(debridForm(route, "Retrouvez les vidéos déjà prêtes dans votre compte.")); return; }
  show(wait("Chargement de votre AllDebrid…"));
  const client = new AllDebrid(key), items = await client.cloud();
  if (!alive()) return;
  const open = async file => {
    const mine = ++turn; show(wait("Préparation du lien…"));
    try { const ready = await client.unlock(file); if (mine === turn) playerPage(ready.name, ready); }
    catch (error) { if (mine === turn) show(failure(error), h("button", { class: "bouton doux", onclick: route }, "Retour")); }
  };
  show(h("h1", {}, "Mon AllDebrid"), h("p", {}, h("button", { class: "lien", onclick: () => { store(DEBRID, null); route(); } }, "Déconnecter AllDebrid")),
    items.length ? h("ul", { class: "lignes" }, items.flatMap(item => item.files.map(file => {
      const name = file.path.split("/").pop(), fit = compatibility(name);
      return h("li", {}, h("button", { class: "ligne", onclick: () => open(file) }, h("span", {}, name), h("span", { class: `etat n${fit.level}` }, fit.label)));
    }))) : h("p", { class: "vide" }, "Aucune vidéo prête dans ce compte."));
}

/* ---------- Démarrage ---------- */
const token = stored(TOKEN);
if (!token) signInPage();
else {
  account = new Account(token);
  const last = stored(PROFILE);
  if (last) {
    try { profiles = await account.profiles(); } catch (error) { expired(error); }
    const profile = profiles.find(entry => entry.id === last && !entry.pinEnabled);
    if (profile) await openProfile(profile); else if (account) await profilePage();
  } else await profilePage();
}
