import {
  Account, AllDebrid, ApiError, LocalCopy, compatibility, details, episodes, folderSources, libraryRows, loadSource, search, streamName,
} from "./core.js";
import { forgetDraft } from "./collections.js";
import { openPlayer } from "./lecteur.js";
import { StreamSearch, sizeLabel } from "./liens.js";
import { externalLink } from "./player.js";
import { posterFor } from "./posters.js";
import { applyAppearance, forgetShared, prefs, setPref } from "./prefs.js";
import { continueWatching, forgetRows, fraction, isWatched, markRows, nextKey } from "./progress.js";
import { icon, settingsPage } from "./settings.js";
import { SharedSettings, clearPending } from "./synchro.js";
import { Trakt } from "./trakt.js";

const vue = document.getElementById("vue");
const barre = document.getElementById("barre");
const TOKEN = "kovelyx.web.session", DEBRID = "kovelyx.web.alldebrid", TRAKT = "kovelyx.trakt", PROFILE = "kovelyx.web.profil";
const stored = name => sessionStorage.getItem(name) ?? localStorage.getItem(name);
const keepSignedIn = () => localStorage.getItem(TOKEN) !== null;
function store(name, value, durable) {
  sessionStorage.removeItem(name); localStorage.removeItem(name);
  if (value) (durable ? localStorage : sessionStorage).setItem(name, value);
}

let account = null, session = null, profiles = [], shared = null;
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
  for (const name of [TOKEN, DEBRID, PROFILE, TRAKT]) store(name, null);
  shared?.close(); clearPending(); forgetDraft(); forgetShared(); account = session = shared = null; profiles = []; applyAppearance(); void LocalCopy.clear();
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
    // Une connexion Trakt par profil, comme dans l'application.
    const accounts = () => { try { return JSON.parse(stored(TRAKT)) || {}; } catch { return {}; } };
    session.trakt = new Trakt(() => accounts()[profile.id], value => { const all = accounts(); if (value) all[profile.id] = value; else delete all[profile.id]; store(TRAKT, Object.keys(all).length ? JSON.stringify(all) : null, keepSignedIn()); });
    shared?.close(); shared = new SharedSettings(account, session); shared.receive(); void shared.flush();
    // Un profil protégé redemande son code à chaque ouverture de la page.
    store(PROFILE, profile.pinEnabled ? null : profile.id, keepSignedIn());
    applyAppearance(); header();
    if (location.hash.length > 1) await route(); else location.hash = "#/";
  } catch (error) {
    if (mine === turn && !expired(error)) show(failure(error), h("button", { class: "bouton doux", onclick: profilePage }, "Retour aux profils"));
  }
}
/** Menu de gauche de Kovelyx TV : même ordre, mêmes icônes, replié sur les icônes et ouvert au survol ou au clavier. */
const MENU = [["", "Accueil", "home"], ["recherche", "Rechercher", "tv_search"], ["bibliotheque", "Bibliothèque", "tv_library"], ["cloud", "Mon AllDebrid", "cloud"], ["parametres", "Paramètres", "tv_settings"]];
const openMenu = on => { barre.classList.toggle("ouvert", on); barre.querySelector(".haut button")?.setAttribute("aria-expanded", String(on)); };
function header() {
  const { profile } = session, face = h("span", { class: "visage" }, profile.displayName.slice(0, 1).toUpperCase());
  if (profile.avatarPath) account.image(profile, "avatar").then(url => { if (url) face.replaceChildren(h("img", { src: url, alt: "" })); }).catch(() => {});
  const nav = h("nav", { id: "menu", "aria-label": "Menu principal", onclick: event => { if (event.target.closest("a,button")) openMenu(false); } },
    h("button", { type: "button", "aria-label": `Profil : ${profile.displayName}`, onclick: profilePage }, face, h("span", {}, profile.displayName)),
    h("div", {}, MENU.map(([page, label, name]) => h("a", { href: `#/${page}`, "data-page": page }, icon(name), h("span", {}, label)))));
  nav.addEventListener("pointerenter", event => { if (event.pointerType === "mouse") openMenu(true); });
  nav.addEventListener("pointerleave", event => { if (event.pointerType === "mouse") openMenu(false); });
  nav.addEventListener("focusin", event => { if (event.target.matches(":focus-visible")) openMenu(true); });
  nav.addEventListener("focusout", event => { if (!nav.contains(event.relatedTarget) && !nav.matches(":hover")) openMenu(false); });
  barre.replaceChildren(
    h("div", { class: "haut" }, h("button", { type: "button", "aria-label": "Menu", "aria-controls": "menu", "aria-expanded": "false", onclick: () => openMenu(!barre.classList.contains("ouvert")) }, icon("menu")),
      h("a", { href: "#/" }, h("img", { src: "./wordmark.svg", alt: "Kovelyx, accueil" }))),
    h("div", { class: "ombre", onclick: () => openMenu(false) }), nav);
  openMenu(false); barre.hidden = false;
}
addEventListener("keydown", event => { if (event.key === "Escape" && barre.classList.contains("ouvert")) { openMenu(false); barre.querySelector(".haut button").focus(); } });

/* ---------- Navigation ---------- */
async function route() {
  if (!session) return;
  const mine = ++turn, alive = () => mine === turn;
  const [page, ...args] = location.hash.slice(2).split("/").map(part => { try { return decodeURIComponent(part); } catch { return ""; } });
  window.scrollTo(0, 0);
  for (const link of barre.querySelectorAll("nav a")) { if (link.dataset.page === (page === "dossier" ? "" : page || "")) link.setAttribute("aria-current", "page"); else link.removeAttribute("aria-current"); }
  try {
    if (page === "dossier") await folderPage(args[0], args[1], alive);
    else if (page === "titre") await titlePage(args[0], args[1], alive);
    else if (page === "episode") await episodePage(...args, alive);
    else if (page === "recherche") await searchPage(args[0], alive);
    else if (page === "cloud") await cloudPage(alive);
    else if (page === "parametres") await settingsPage(args[0], {
      h, show, session, account, failure, alive, profilePage, signOut, debridForm,
      onSync: report => { shared.report = report; }, debridKey: () => stored(DEBRID), setDebridKey: value => store(DEBRID, value, keepSignedIn()),
    });
    else if (page === "bibliotheque") libraryPage();
    else homePage(alive);
  } catch (error) { if (alive() && !expired(error)) show(failure(error)); }
}
addEventListener("hashchange", route);
/** Reprend ce qui a changé sur un autre appareil, au retour sur l'onglet et de temps en temps. Jamais pendant une vidéo. */
let syncing = false;
async function syncNow(least) {
  if (!session || syncing || stopPlayer || document.hidden) return;
  const mine = session; syncing = true;
  try {
    const news = await account.reload(mine, least);
    if (session !== mine) return;
    void shared.flush();
    if (!news) return;
    shared.receive(); applyAppearance();
    const page = location.hash.slice(2).split("/")[0], at = scrollY;
    if (stopPlayer || !["", "bibliotheque"].includes(page)) return;
    if (page) libraryPage(); else { const visit = ++turn; homePage(() => visit === turn); }
    scrollTo(0, at);
  } catch (error) { if (session === mine) expired(error); } finally { syncing = false; }
}
document.addEventListener("visibilitychange", () => { void syncNow(60000); });
addEventListener("online", () => { void shared?.flush(); });
setInterval(() => { void syncNow(300000); }, 60000);

const titleTile = (item, screen) => h("a", { class: "tuile", href: `#/titre/${item.type}/${encodeURIComponent(item.tmdbId ? `tmdb:${item.tmdbId}` : item.id)}` },
  h("span", { class: "cadre" }, picture(posterFor(session.posters, screen, item), item.name, item.poster)), item.name, h("small", {}, item.date.slice(0, 4)));

/** Rangée « Continuer à regarder » : l'image et l'épisode suivant viennent de TMDB, pas du serveur de comptes. */
function resumeRow(alive) {
  const list = continueWatching(session.state.rows, prefs.dismissed);
  if (!list.length) return null;
  const line = h("div", { class: "defile" }), row = h("section", { class: "rangee" }, h("h2", {}, "Continuer à regarder"), line);
  for (const entry of list) {
    const tile = h("a", { class: "tuile" }, h("span", { class: "cadre" }, h("span", { class: "sansimage" }, entry.title)), entry.title);
    const box = h("div", { class: "reprise" }, tile);
    line.append(box);
    const drop = () => { box.remove(); if (!line.children.length) row.remove(); };
    const remove = h("button", { class: "retirer", type: "button", "aria-label": `Retirer ${entry.title} de Continuer à regarder`, onclick: async () => {
      remove.disabled = true;
      try {
        if (entry.next) setPref("dismissed", [...new Set([...prefs.dismissed, nextKey(entry)])]);
        else await account.saveHistory(session, forgetRows(session.state.rows, entry.parentMetaId));
        drop();
      } catch (error) { if (!expired(error)) { remove.disabled = false; remove.title = "Le serveur ne répond pas. Réessayez."; } }
    } }, "✕");
    box.append(remove);
    void (async () => {
      try {
        const type = entry.contentType === "movie" ? "movie" : "series";
        const item = await details(session, reference(type, entry.parentMetaId));
        let episode = type === "series" && entry.seasonNumber != null ? { season: entry.seasonNumber, number: entry.episodeNumber } : null;
        if (entry.next) { do episode = await following(item, episode); while (episode && isWatched(session.state.rows, item, episode)); if (!episode) { if (alive()) drop(); return; } }
        if (!alive()) return;
        tile.href = episode ? episodeLink(item, episode) : `#/titre/${type}/tmdb:${item.tmdbId}`;
        const bar = h("progress", { max: 100, "aria-label": "Déjà vu" }); bar.value = Math.round(fraction(entry) * 100);
        tile.classList.toggle("flou", Boolean(entry.next && prefs.blurNext));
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
  }, "library"))) : h("p", { class: "vide" }, "Aucun titre enregistré. Ouvrez la fiche d’un film ou d’une série, puis « Ajouter à la bibliothèque »."));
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
  void syncNow(60000);
  const resume = prefs.continueWatching && resumeRow(alive);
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
  const input = h("input", { type: "search", placeholder: "Rechercher un film, une série", "aria-label": "Rechercher un film, une série" }); input.value = text || "";
  const form = h("form", { class: "recherche", role: "search", onsubmit: event => { event.preventDefault(); input.blur(); if (input.value.trim()) location.hash = `#/recherche/${encodeURIComponent(input.value.trim())}`; } }, icon("tv_search"), input);
  if (!text) { show(h("h1", {}, "Rechercher"), form); input.focus(); return; }
  const result = h("div", {}, wait("Recherche…"));
  show(form, result);
  const items = await search(session, text);
  if (alive()) result.replaceChildren(h("h1", {}, `Résultats pour « ${text} »`), items.length ? h("div", { class: "grille" }, items.map(item => titleTile(item, "search"))) : h("p", { class: "vide" }, "Aucun titre trouvé."));
}

const reference = (type, id) => /^tmdb:\d+$/.test(id) ? { type, tmdbId: Number(id.slice(5)) } : { type, id };
async function titlePage(type, id, alive) {
  show(wait("Chargement de la fiche…"));
  const item = await details(session, reference(type, id));
  if (!alive()) return;
  const body = h("section", {}), problem = h("div", {});
  /** Bouton à deux états ; la page ne change qu'une fois l'envoi accepté par le compte. */
  const switcher = (labels, state, run, style = "bouton doux") => {
    const button = h("button", { class: style, type: "button", onclick: async () => {
      button.disabled = true; problem.replaceChildren();
      try { await run(!state()); } catch (error) { if (alive() && !expired(error)) problem.replaceChildren(failure(error)); }
      button.disabled = false; draw();
    } });
    const draw = () => labels(button, state()); draw();
    button.draw = draw; return button;
  };
  const words = (on, off) => (button, state) => { button.textContent = state ? on : off; button.setAttribute("aria-pressed", String(state)); };
  const mark = async (rows, on) => { await account.saveHistory(session, markRows(session.state.rows, item, rows, on)); if (session.trakt.connected) await session.trakt.mark(item, rows, on); };
  const actions = h("div", { class: "actions" }, switcher(words("Retirer de la bibliothèque", "Ajouter à la bibliothèque"), () => libraryRows(session.state.rows, item).length > 0, on => account.saveLibrary(session, item, on)),
    item.type === "movie" && switcher(words("Marquer comme non vu", "Marquer comme vu"), () => isWatched(session.state.rows, item, null), on => mark([null], on)));
  show(h("section", { class: "fiche" }, h("div", { class: "affiche" }, picture(posterFor(session.posters, "details", item), item.name, item.poster)),
    h("div", {}, h("h1", {}, item.name),
      h("p", { class: "meta" }, [item.year, item.runtime && `${item.runtime} min`, item.rating ? `${item.rating.toFixed(1).replace(".", ",")} / 10` : null, item.genres.join(", ")].filter(Boolean).join(" · ")),
      h("p", {}, item.overview || "Pas de résumé en français."), actions, problem)), body);
  if (item.type === "movie") { await listStreams(body, item, null, alive); return; }
  const list = h("ul", { class: "lignes" }), whole = h("div", { class: "actions" });
  const tabs = h("div", { class: "onglets" }, item.seasons.map(season => h("button", { onclick: () => open(season.number) }, season.name)));
  body.append(h("h2", {}, "Épisodes"), tabs, whole, list);
  let current = 0;
  async function open(number) {
    const mine = ++current;
    [...tabs.children].forEach((tab, i) => tab.setAttribute("aria-pressed", String(item.seasons[i].number === number)));
    list.replaceChildren(h("li", {}, wait("Chargement…"))); whole.replaceChildren();
    try {
      const rows = await episodes(session, item.tmdbId, number);
      if (!alive() || mine !== current) return;
      const seen = e => isWatched(session.state.rows, item, e), redraw = [];
      const refresh = () => { for (const draw of redraw) draw(); };
      list.replaceChildren(...rows.map(e => {
        const state = h("span", { class: "etat" }), button = switcher((node, on) => { node.textContent = on ? "✓" : "○"; node.setAttribute("aria-pressed", String(on)); node.setAttribute("aria-label", `Marquer l'épisode ${e.number} comme ${on ? "non vu" : "vu"}`); },
          () => seen(e), async on => { await mark([e], on); refresh(); }, "vu");
        redraw.push(() => { state.classList.toggle("n0", seen(e)); state.textContent = seen(e) ? "Vu" : e.date ? new Date(e.date).toLocaleDateString("fr-FR") : ""; button.draw(); });
        return h("li", {}, h("button", { class: "ligne", onclick: () => { location.hash = episodeLink(item, e); } }, h("span", {}, `${e.number}. ${e.name}`), state), button);
      }));
      const today = new Date().toISOString().slice(0, 10), out = rows.filter(e => e.date && e.date <= today);
      if (out.length) { const button = switcher(words("Marquer la saison comme non vue", "Marquer la saison comme vue"), () => out.every(seen), async on => { await mark(out, on); refresh(); }); whole.replaceChildren(button); redraw.push(button.draw); }
      refresh();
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
let manual = false; // Retour depuis le lecteur : ne pas relancer la vidéo toute seule.
async function listStreams(body, item, episode, alive) {
  const automatic = prefs.autoPlay && !manual && prefs.player === "interne";
  manual = false;
  if (!item.imdbId) { body.append(failure(new ApiError("Ce titre n'a pas d'identifiant IMDb : les extensions ne peuvent pas le chercher."))); return; }
  if (!session.addons.length) { body.append(h("h2", {}, "Regarder"), h("p", { class: "vide" }, "Aucune extension par lien n'est active sur ce profil.")); return; }
  const status = h("div", {}, wait("Recherche des liens…")), list = h("ul", { class: "lignes" }), errors = h("div", {}), hidden = h("p", { class: "vide" });
  body.append(h("h2", {}, "Regarder"), status, list, hidden, errors);
  const found = new StreamSearch(session, item, episode);
  const unwatch = found.watch(() => {
    if (!alive()) return;
    const { visible } = found, masked = found.found.length - visible.length;
    errors.replaceChildren(...found.errors.map(result => h("p", { class: "vide" }, `${result.addon} : ${result.error}`)));
    hidden.textContent = masked ? `Liens illisibles masqués : ${masked}. Vous pouvez les afficher dans Paramètres, Lecture, Flux et P2P.` : "";
    list.replaceChildren(...visible.slice(0, 60).map(entry => h("li", {}, h("button", { class: "ligne", onclick: () => play(item, entry, episode, found) },
      h("span", {}, [entry.stream.name, entry.stream.title || entry.stream.description].filter(Boolean).join("\n") || entry.addon,
        h("small", {}, [prefs.addonLogos && entry.addon, prefs.sizeBadges && sizeLabel(entry.stream)].filter(Boolean).join(" · "))), h("span", { class: `etat n${entry.fit.level}` }, entry.fit.label)))));
  });
  try { await found.done; } finally { unwatch(); }
  if (!alive()) return;
  status.replaceChildren(found.found.length ? "" : h("p", { class: "vide" }, "Aucun lien trouvé."));
  const pick = automatic && found.usable(stored(DEBRID))[0];
  if (pick) await play(item, pick, episode, found);
}

/** Adresse à lire : celle de l'extension, ou celle qu'AllDebrid prépare. */
async function prepare(stream, episode) {
  if (stream.url) return { url: stream.url, name: streamName(stream) };
  const key = stored(DEBRID);
  if (!key) throw new ApiError("Ce lien passe par AllDebrid. Connectez votre compte dans Paramètres, Services et métadonnées.");
  try { return await new AllDebrid(key).resolve(stream, episode); }
  catch (error) { throw error instanceof ApiError ? error : new ApiError("AllDebrid n'a pas pu préparer ce lien. Essayez-en un autre."); }
}
async function play(item, entry, episode, found) {
  const { stream, addon, addonId } = entry, title = episode ? `${item.name}, S${episode.season} E${episode.number}` : item.name;
  if (!stream.url && !stored(DEBRID)) { turn++; show(debridForm(() => play(item, entry, episode, found), "Ce lien passe par votre compte AllDebrid.")); return; }
  if (prefs.player === "externe") {
    const mine = ++turn; show(wait("Préparation du lien…"));
    try { const file = await prepare(stream, episode); if (mine === turn) externalPage(title, file, backToLinks); }
    catch (error) { if (mine === turn) show(failure(error), h("button", { class: "bouton doux", onclick: backToLinks }, "Retour aux liens")); }
    return;
  }
  playerPage({ media: { item, episode, stream, addon, addonId }, search: found, title });
}
const backToLinks = () => { manual = true; return route(); };

function playerPage(first, leave = backToLinks) {
  turn++; show();
  stopPlayer = openPlayer(stage => vue.replaceChildren(stage), first, { h, session, account, prepare, leave, link: episodeLink, debrid: () => stored(DEBRID) });
}
function externalPage(title, file, leave) {
  const copy = h("button", { class: "bouton doux", onclick: async () => {
    try { await navigator.clipboard.writeText(file.url); copy.textContent = "Lien copié"; } catch { copy.textContent = "Copie refusée par le navigateur"; }
  } }, "Copier le lien");
  const vlc = h("button", { class: "bouton", onclick: () => {
    const target = externalLink(title, file.url);
    if (target.href) { location.href = target.href; return; }
    const url = URL.createObjectURL(new Blob([target.file], { type: "audio/x-mpegurl" }));
    h("a", { href: url, download: "kovelyx.m3u" }).click(); setTimeout(() => URL.revokeObjectURL(url), 1000);
  } }, "Ouvrir dans VLC");
  show(h("h1", {}, title), h("p", { class: "note" }, "Lecteur externe : VLC doit être installé sur cet appareil. Sur ordinateur, ouvrez le petit fichier téléchargé."),
    h("div", { class: "actions" }, vlc, copy, h("button", { class: "bouton doux", onclick: leave }, "Retour")), h("p", { class: "vide" }, file.name.split("\n")[0]));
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
    try { const ready = await client.unlock(file); if (mine !== turn) return; if (prefs.player === "externe") externalPage(ready.name, ready, route); else playerPage({ file: ready, title: ready.name }, route); }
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
