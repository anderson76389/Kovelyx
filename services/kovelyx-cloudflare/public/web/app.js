import {
  Account, AllDebrid, ApiError, LocalCopy, addonSubtitles, compatibility, details, episodes, folderSources, loadSource, search, streamName, streams,
} from "./core.js";
import { adaptive, embeddedTracks, externalLink, start } from "./player.js";
import { posterFor } from "./posters.js";
import { continueWatching, findProgress, follow, fraction, isDone, isWatched } from "./progress.js";
import { FITS, SPEEDS, applyAppearance, prefs, setPref, settingsPage, subtitleStyle } from "./settings.js";
import { SubtitleTrack, audioRank, decode, languageName, loadSubtitles, parseSubtitles, rank, wanted } from "./subtitles.js";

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
  account = session = null; profiles = []; applyAppearance(null); void LocalCopy.clear();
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
      await LocalCopy.clear();
      account.store = new LocalCopy(keep.checked);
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
      if (profile.avatarPath) account.image(profile, "avatar").then(url => {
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
    h("button", { class: "lien", onclick: () => { location.hash = "#/bibliotheque"; } }, "Bibliothèque"),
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
    else if (page === "bibliotheque") libraryPage();
    else homePage(alive);
  } catch (error) { if (alive() && !expired(error)) show(failure(error)); }
}
addEventListener("hashchange", route);

const titleTile = (item, screen) => h("a", { class: "tuile", href: `#/titre/${item.type}/${encodeURIComponent(item.tmdbId ? `tmdb:${item.tmdbId}` : item.id)}` },
  h("span", { class: "cadre" }, picture(posterFor(session.posters, screen, item), item.name, item.poster)), item.name, h("small", {}, item.date.slice(0, 4)));

/** Rangée « Continuer à regarder » : l'image et l'épisode suivant viennent de TMDB, pas du serveur de comptes. */
function resumeRow(alive) {
  const list = continueWatching(session.state.rows);
  if (!list.length) return null;
  const line = h("div", { class: "defile" }), row = h("section", { class: "rangee" }, h("h2", {}, "Continuer à regarder"), line);
  for (const entry of list) {
    const tile = h("a", { class: "tuile" }, h("span", { class: "cadre" }, h("span", { class: "sansimage" }, entry.title)), entry.title);
    line.append(tile);
    void (async () => {
      const drop = () => { tile.remove(); if (!line.children.length) row.remove(); };
      try {
        const type = entry.contentType === "movie" ? "movie" : "series";
        const item = await details(session, reference(type, entry.parentMetaId));
        let episode = type === "series" && entry.seasonNumber != null ? { season: entry.seasonNumber, number: entry.episodeNumber } : null;
        if (entry.next) { episode = await following(item, episode); if (!episode) { if (alive()) drop(); return; } }
        if (!alive()) return;
        tile.href = episode ? episodeLink(item, episode) : `#/titre/${type}/tmdb:${item.tmdbId}`;
        const bar = h("progress", { max: 100, "aria-label": "Déjà vu" }); bar.value = Math.round(fraction(entry) * 100);
        tile.replaceChildren(h("span", { class: "cadre" }, picture(posterFor(session.posters, "continue_watching", item), item.name, item.poster)),
          entry.next ? "" : bar, item.name, h("small", {}, episode ? `${entry.next ? "Suivant : " : ""}S${episode.season} E${episode.number}` : "Film"));
      } catch { if (alive()) drop(); }
    })();
  }
  return row;
}
function libraryPage() {
  const items = Object.values(session.state.rows).filter(row => row.category === "library" && !row.deleted && row.payload?.id && row.payload.name)
    .map(row => row.payload).sort((a, b) => (b.savedAtEpochMs || 0) - (a.savedAtEpochMs || 0));
  show(h("h1", {}, "Bibliothèque"), items.length ? h("div", { class: "grille" }, items.map(entry => titleTile({
    id: entry.id, type: entry.type === "movie" ? "movie" : "series", name: entry.name, date: String(entry.releaseInfo || ""),
    poster: /^https?:/.test(entry.poster || "") ? entry.poster.replace(/^http:/, "https:") : null,
  }, "library"))) : h("p", { class: "vide" }, "Aucun titre enregistré. Ajoutez-en depuis une application Kovelyx."));
}
const episodeLink = (item, episode) => `#/episode/${item.tmdbId}/${episode.season}/${episode.number}`;
/** Épisode suivant déjà diffusé, dans la saison ou au début de la prochaine. */
async function following(item, episode) {
  const today = new Date().toISOString().slice(0, 10), aired = e => e.date && e.date <= today;
  const next = (await episodes(session, item.tmdbId, Number(episode.season))).find(e => e.number > Number(episode.number));
  if (next) return aired(next) ? next : null;
  const season = item.seasons.find(s => s.number > Number(episode.season));
  const first = season && (await episodes(session, item.tmdbId, season.number))[0];
  return first && aired(first) ? first : null;
}

function homePage(alive) {
  account.refresh(session).catch(() => {}); // au plus une requête toutes les dix minutes
  const resume = resumeRow(alive);
  if (!session.collections.length && !resume) {
    show(h("h1", {}, "Aucune collection"), h("p", { class: "vide" }, "Ce profil n'a pas encore de collection synchronisée. Ouvrez-le une fois dans Kovelyx, ou publiez-le depuis Ma-Collection."));
    return;
  }
  show(...[resume].filter(Boolean), ...session.collections.map(collection => h("section", { class: "rangee" }, h("h2", {}, collection.title),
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
        location.hash = episodeLink(item, e);
      } }, h("span", {}, `${e.number}. ${e.name}`), h("span", { class: `etat${isWatched(session.state.rows, item, e) ? " n0" : ""}` },
        isWatched(session.state.rows, item, e) ? "Vu" : e.date && new Date(e.date).toLocaleDateString("fr-FR"))))));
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
let chained = null; // Épisode suivant demandé : même extension et même groupe de liens si possible.
let manual = false; // Retour depuis le lecteur : ne pas relancer la vidéo toute seule.
async function listStreams(body, item, episode, alive) {
  const wish = chained, automatic = (prefs.autoPlay || wish) && !manual && prefs.player === "interne";
  chained = null; manual = false;
  const languages = prefs.audioFirst ? wanted(prefs.audio1, prefs.audio2) : [];
  if (!item.imdbId) { body.append(failure(new ApiError("Ce titre n'a pas d'identifiant IMDb : les extensions ne peuvent pas le chercher."))); return; }
  if (!session.addons.length) { body.append(h("h2", {}, "Regarder"), h("p", { class: "vide" }, "Aucune extension par lien n'est active sur ce profil.")); return; }
  const id = episode ? `${item.imdbId}:${Number(episode.season)}:${Number(episode.number)}` : item.imdbId;
  const status = h("div", {}, wait("Recherche des liens…")), list = h("ul", { class: "lignes" }), errors = h("div", {}), hidden = h("p", { class: "vide" });
  body.append(h("h2", {}, "Regarder"), status, list, hidden, errors);
  const found = [];
  await streams(session, item.type, id, result => {
    if (!alive()) return;
    if (result.error) { errors.append(h("p", { class: "vide" }, `${result.addon} : ${result.error}`)); return; }
    for (const stream of result.streams) found.push({ stream, addon: result.addon, addonId: result.id, order: found.length, fit: streamFit(stream),
      language: languages.length ? audioRank(`${streamName(stream)} ${stream.name || ""} ${stream.title || stream.description || ""}`, languages) : 0 });
    found.sort((a, b) => a.fit.level - b.fit.level || a.language - b.language || a.order - b.order);
    const visible = prefs.hideUnreadable && prefs.player === "interne" ? found.filter(entry => entry.fit.level < 2) : found;
    hidden.textContent = visible.length < found.length ? `Liens illisibles masqués : ${found.length - visible.length}. Vous pouvez les afficher dans Paramètres, Lecture.` : "";
    list.replaceChildren(...visible.slice(0, 60).map(({ stream, addon, addonId, fit }) => h("li", {}, h("button", { class: "ligne", onclick: () => play(item, stream, episode, addonId) },
      h("span", {}, [stream.name, stream.title || stream.description].filter(Boolean).join("\n") || addon), h("span", { class: `etat n${fit.level}` }, fit.label)))));
  });
  if (!alive()) return;
  status.replaceChildren(found.length ? "" : h("p", { class: "vide" }, "Aucun lien trouvé."));
  const usable = found.filter(entry => entry.fit.level < 2 && (entry.stream.url || stored(DEBRID)));
  const group = entry => entry.stream.behaviorHints?.bingeGroup;
  const pick = automatic && ((wish?.group && usable.find(entry => entry.addonId === wish.addonId && group(entry) === wish.group)) || usable[0]);
  if (pick) await play(item, pick.stream, episode, pick.addonId);
}

async function play(item, stream, episode, addonId) {
  const mine = ++turn, media = { item, episode, stream, addonId };
  const title = episode ? `${item.name}, S${episode.season} E${episode.number}` : item.name;
  if (stream.url) { playerPage(title, { url: stream.url, name: streamName(stream) }, { media }); return; }
  const key = stored(DEBRID);
  if (!key) { show(debridForm(() => play(item, stream, episode, addonId), "Ce lien passe par votre compte AllDebrid.")); return; }
  show(wait("Préparation du lien chez AllDebrid…"));
  try {
    const file = await new AllDebrid(key).resolve(stream, episode);
    if (mine === turn) playerPage(title, file, { media });
  } catch (error) { if (mine === turn) show(failure(error), h("button", { class: "bouton doux", onclick: backToLinks }, "Retour aux liens")); }
}

const backToLinks = () => { manual = true; return route(); };
const clock = value => [Math.floor(value / 3600), Math.floor(value / 60) % 60, Math.floor(value) % 60].filter((part, i) => i || part).map((part, i) => i ? String(part).padStart(2, "0") : part).join(":");

/** Bouton qui ouvre un panneau sous la vidéo ; un seul panneau à la fois. */
function panels() {
  const box = h("section", { class: "panneau", hidden: true });
  let open = null;
  const button = (label, draw) => {
    const node = h("button", { class: "bouton doux", "aria-expanded": "false", onclick: () => {
      for (const other of node.parentNode.querySelectorAll("[aria-expanded]")) other.setAttribute("aria-expanded", "false");
      if (open === label) { open = null; box.hidden = true; return; }
      open = label; box.hidden = false; node.setAttribute("aria-expanded", "true"); box.replaceChildren(h("h2", {}, label), ...draw());
    } }, label);
    return node;
  };
  return { box, button };
}
const options = (rows, empty) => rows.length ? h("ul", { class: "lignes" }, rows.map(({ label, state, active, pick }) => h("li", {},
  h("button", { class: "ligne", "aria-pressed": String(Boolean(active)), onclick: pick }, h("span", {}, label), h("span", { class: `etat${active ? " n0" : ""}` }, active ? "Choisi" : state || ""))))) : h("p", { class: "vide" }, empty);

/** Choix des sous-titres : ceux de la vidéo, ceux des extensions, ou un fichier. */
function subtitleChoice(video, media, player, warn) {
  const own = new SubtitleTrack(video), languages = wanted(prefs.sub1, prefs.sub2);
  own.draw(subtitleStyle());
  let offers = (media?.stream.subtitles || []).map(entry => ({ entry, from: "Lien" })), current = null, touched = false, loading = Boolean(media?.item.imdbId), attempt = 0;
  const list = h("div", {});
  const embedded = () => embeddedTracks(video, player(), own.track).text;
  const off = () => { attempt++; for (const track of embedded()) if (track.active) track.select(false); own.set([]); current = null; };
  const pickEmbedded = track => { off(); track.select(true); current = `${track.language}|${track.label}`; draw(); };
  const pickAddon = async offer => {
    off(); const mine = attempt; current = offer; draw();
    try {
      const cues = await loadSubtitles(offer.entry.url);
      if (mine !== attempt) return;
      if (!cues.length) throw new Error("Ce sous-titre est vide ou dans un format inconnu.");
      own.set(cues);
    } catch (error) { if (mine === attempt) { current = null; draw(); warn(error.message); } }
  };
  const language = offer => offer.entry.lang || offer.entry.language || offer.entry.label || "";
  function draw() {
    const inside = embedded(), only = prefs.subPreferredOnly && languages.length;
    const shown = offers.filter(offer => !only || rank(language(offer), languages) < languages.length)
      .sort((a, b) => rank(language(a), languages) - rank(language(b), languages) || languageName(language(a)).localeCompare(languageName(language(b)), "fr"));
    list.replaceChildren(options([
      { label: "Désactivés", active: !current, pick: () => { touched = true; off(); draw(); } },
      ...inside.map(track => ({ label: [languageName(track.language), track.label, track.forced && "forcés"].filter(Boolean).join(", "), state: "Dans la vidéo", active: current === `${track.language}|${track.label}`, pick: () => { touched = true; pickEmbedded(track); } })),
      ...shown.slice(0, 80).map(offer => ({ label: languageName(language(offer)), state: offer.from, active: current === offer, pick: () => { touched = true; void pickAddon(offer); } })),
      ...(current === "fichier" ? [{ label: "Fichier ouvert", active: true, pick: () => {} }] : []),
    ]), loading ? wait("Recherche des sous-titres…") : shown.length || inside.length ? "" : h("p", { class: "vide" }, "Aucun sous-titre trouvé. Une extension de sous-titres peut en ajouter."));
  }
  /** Choix automatique : sous-titres forcés ou de la langue voulue, tant que la personne n'a rien choisi. */
  function choose() {
    if (touched || current || !languages.length) return;
    const best = rows => rows.filter(row => row.at < languages.length).sort((a, b) => a.at - b.at)[0];
    const inside = embedded().map(track => ({ track, at: rank(track.language, languages) }));
    const track = (prefs.subForced && best(inside.filter(row => row.track.forced))) || best(inside.filter(row => !row.track.forced));
    const offer = best(offers.map(entry => ({ entry, at: rank(language(entry), languages) })));
    if (track && (!offer || track.at <= offer.at)) pickEmbedded(track.track);
    else if (offer && !loading) void pickAddon(offer.entry);
  }
  if (loading) {
    const { item, episode } = media, id = episode ? `${item.imdbId}:${Number(episode.season)}:${Number(episode.number)}` : item.imdbId;
    addonSubtitles(session, item.type, id, (from, rows) => { offers = offers.concat(rows.filter(row => /^https?:/.test(row.url || "")).map(entry => ({ entry, from }))); if (video.isConnected) draw(); })
      .finally(() => { loading = false; if (video.isConnected) { draw(); choose(); } });
  }
  const delay = h("output", {}, "0 s");
  const shift = value => h("button", { class: "bouton doux", type: "button", onclick: () => {
    own.delay = value ? Math.max(-60, Math.min(60, Math.round((own.delay + value) * 10) / 10)) : 0;
    delay.textContent = `${String(own.delay).replace(".", ",")} s`; own.draw();
  } }, value ? `${value > 0 ? "+" : "-"}${String(Math.abs(value)).replace(".", ",")} s` : "Remettre à zéro");
  const file = h("input", { type: "file", accept: ".srt,.vtt,.ass,.ssa", onchange: async () => {
    if (!file.files[0]) return;
    const cues = parseSubtitles(decode(new Uint8Array(await file.files[0].arrayBuffer())));
    if (!cues.length) { warn("Ce fichier ne contient pas de sous-titres lisibles."); return; }
    touched = true; off(); own.set(cues); current = "fichier"; draw();
  } });
  return { choose, panel: () => { draw(); return [list,
    h("h3", {}, "Délai"), h("div", { class: "actions" }, shift(-0.5), shift(-0.1), delay, shift(0.1), shift(0.5), shift(0)),
    h("label", {}, "Ouvrir un fichier de sous-titres (.srt, .vtt, .ass)", file),
    h("p", { class: "meta" }, "Taille, couleur et langues : Paramètres, Sous-titres et audio.")]; } };
}

function playerPage(title, file, { media = null, engine = prefs.engine, at = null } = {}) {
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
  const back = h("button", { class: `bouton${external ? " doux" : ""}`, onclick: backToLinks }, "Retour");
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
  video.style.objectFit = prefs.fit;
  const { box, button } = panels();
  let player = null;
  const subtitles = subtitleChoice(video, media, () => player, warn);
  const audio = () => {
    const tracks = embeddedTracks(video, player).audio, list = h("div", {});
    const draw = active => list.replaceChildren(options(tracks.map((track, index) => ({ label: [languageName(track.language), track.label].filter(Boolean).join(", "),
      active: index === active, pick: () => { track.select(); draw(index); } })),
    "Ce navigateur ne montre pas les pistes audio de ce fichier. Choisissez un lien dans votre langue, ou ouvrez-le dans VLC."));
    draw(tracks.findIndex(track => track.active)); return [list];
  };
  const speed = () => {
    const pick = h("div", {}), draw = () => pick.replaceChildren(options(Object.entries(SPEEDS).map(([value, label]) => ({ label, active: Number(value) === video.playbackRate, pick: () => { video.playbackRate = Number(value); draw(); } }))));
    draw(); return [pick];
  };
  const format = () => {
    const pick = h("div", {}), draw = () => pick.replaceChildren(options(Object.entries(FITS).map(([value, label]) => ({ label, active: value === prefs.fit, pick: () => { setPref("fit", value); video.style.objectFit = value; draw(); } }))));
    draw(); return [pick];
  };
  const goNext = async () => {
    try {
      const episode = await following(media.item, media.episode);
      if (!video.isConnected) return;
      if (!episode) { warn("Pas d'épisode suivant disponible."); return; }
      chained = { addonId: media.addonId, group: media.stream.behaviorHints?.bingeGroup };
      location.hash = episodeLink(media.item, episode);
    } catch (error) { if (video.isConnected) warn(error.message); }
  };
  const next = media?.episode && h("button", { class: "bouton doux", onclick: goNext }, "Épisode suivant");
  if (next) video.addEventListener("ended", () => { if (prefs.nextEpisode) void goNext(); });
  const used = h("span", { class: "etat" });
  const change = h("button", { class: "bouton doux" }, "Changer de moteur");
  show(h("section", { class: "lecteur" }, h("h1", {}, title), video, note,
    h("div", { class: "actions" }, back, button("Sous-titres", subtitles.panel), button("Audio", audio), button("Vitesse", speed), button("Format", format), next), box,
    h("div", { class: "actions" }, vlc, copy, change, used), name));
  if (!secure) { warn("Ce lien n'est pas sécurisé (http) : le navigateur le bloque. Ouvrez-le dans VLC."); return; }

  const saved = media && findProgress(session.state.rows, media.item, media.episode);
  const resume = at ?? (saved && !isDone(saved) && saved.lastPositionMs >= 10000 ? saved.lastPositionMs / 1000 : 0);
  const unfollow = media && follow(video, account, session, media.item, media.episode);
  let stopEngine = null;
  stopPlayer = () => { unfollow?.(); void stopEngine?.(); };
  const ready = () => {
    video.defaultPlaybackRate = video.playbackRate = Number(prefs.speed);
    if (resume && resume < video.duration - 5) {
      video.currentTime = resume;
      if (at === null) note.replaceChildren(h("p", { class: "note" }, `Reprise à ${clock(resume)}. `, h("button", { class: "souligne", onclick: () => { video.currentTime = 0; note.replaceChildren(); } }, "Recommencer au début")));
    }
    subtitles.choose();
  };
  if (video.readyState) ready(); else video.addEventListener("loadedmetadata", ready, { once: true });
  start(video, file.url, engine, wanted(prefs.audio1, prefs.audio2), () => warn("Ce navigateur ne peut pas lire ce fichier. Essayez un autre lien, ou ouvrez-le dans VLC.")).then(result => {
    if (!video.isConnected) { result.stop(); return; }
    stopEngine = result.stop; player = result.player || null;
    // Safari montre les pistes audio des fichiers : la langue préférée est choisie d'emblée.
    if (!player) video.addEventListener("loadedmetadata", () => {
      const languages = wanted(prefs.audio1, prefs.audio2), best = embeddedTracks(video, null).audio.map(track => ({ track, at: rank(track.language, languages) })).sort((a, b) => a.at - b.at)[0];
      if (best && best.at < languages.length && !best.track.active) best.track.select();
    }, { once: true });
    subtitles.choose();
    used.textContent = `Moteur : ${result.engine === "shaka" ? "Shaka Player" : "navigateur"}`;
    if (result.fallback) warn("Shaka Player n'a pas pu ouvrir ce fichier. Le lecteur du navigateur a pris le relais.");
    change.addEventListener("click", () => playerPage(title, file, { media, engine: result.engine === "shaka" ? "navigateur" : "shaka", at: video.currentTime }));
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
  account = new Account(token, new LocalCopy(keepSignedIn()));
  const last = stored(PROFILE);
  if (last) {
    try { profiles = await account.profiles(); } catch (error) { expired(error); }
    const profile = profiles.find(entry => entry.id === last && !entry.pinEnabled);
    if (profile) await openProfile(profile); else if (account) await profilePage();
  } else await profilePage();
}
