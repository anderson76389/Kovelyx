// Éditeur des collections. Les documents du compte sont changés en place : une clé inconnue de la page est toujours gardée.
import { ApiError, folderSources, manifests, tmdb } from "./core.js";

const SHAPES = { poster: "Affiche", landscape: "Paysage", square: "Carré" };
export const TMDB_TYPES = { LIST: ["Liste TMDB", "list"], COLLECTION: ["Saga", "collection"], COMPANY: ["Studio", "company"], NETWORK: ["Chaîne ou plateforme", "network"], PERSON: ["Acteur ou actrice", "person"], DIRECTOR: ["Réalisation", "person"] };

/* ---------- Règles, sans interface ---------- */
const rowOf = (draft, id) => draft.layout.items.find(item => item.is_collection && item.collection_id === id);
export const newDraft = (session, rows = session.state.rows) => ({ session,
  collections: structuredClone(session.catalogue.collections || []), layout: { ...structuredClone(session.catalogue.layout || {}), items: structuredClone(session.catalogue.layout?.items || []) },
  dirty: new Set(), revisions: Object.fromEntries(["collections", "layout"].map(kind => [kind, rows[`preferences|catalogue_${kind}`]?.revision || 0])) });
/** Toutes les collections, masquées comprises, dans l'ordre de l'accueil. */
export function ordered(draft) {
  return draft.collections.map((collection, index) => { const row = rowOf(draft, collection.id); return { collection, on: row?.enabled !== false, order: row?.order ?? 10000 + index }; })
    .sort((a, b) => Number(Boolean(b.collection.pinToTop)) - Number(Boolean(a.collection.pinToTop)) || a.order - b.order);
}
/** Donne une ligne de disposition à chaque collection et numérote tout, sans déplacer les catalogues d'extensions. */
function settle(draft) {
  for (const { collection } of ordered(draft)) if (!rowOf(draft, collection.id)) draft.layout.items.push({ addon_id: "", type: "", catalog_id: "", enabled: true, order: 1e6 + draft.layout.items.length, custom_title: "", is_collection: true, collection_id: collection.id, key: `collection_${collection.id}` });
  draft.layout.items = draft.layout.items.map((item, at) => [item, at]).sort(([a, i], [b, j]) => (a.order ?? 0) - (b.order ?? 0) || i - j).map(([item], order) => ({ ...item, order }));
  draft.dirty.add("layout");
}
export function setEnabled(draft, id, on) { settle(draft); rowOf(draft, id).enabled = on; }
export function moveCollection(draft, id, step) {
  settle(draft);
  const list = ordered(draft), at = list.findIndex(entry => entry.collection.id === id), other = list[at + step];
  if (!other || Boolean(other.collection.pinToTop) !== Boolean(list[at].collection.pinToTop)) return false;
  const a = rowOf(draft, id), b = rowOf(draft, other.collection.id);
  [a.order, b.order] = [b.order, a.order];
  settle(draft); return true;
}
export function rename(draft, collection, title) {
  collection.title = title; draft.dirty.add("collections");
  const row = rowOf(draft, collection.id);
  if (row?.custom_title) { row.custom_title = ""; draft.dirty.add("layout"); }
}
export function removeCollection(draft, id) {
  draft.collections = draft.collections.filter(collection => collection.id !== id); draft.dirty.add("collections");
  if (rowOf(draft, id)) { draft.layout.items = draft.layout.items.filter(item => !(item.is_collection && item.collection_id === id)); settle(draft); }
}
export function moveIn(list, at, step) {
  if (!list[at] || !list[at + step]) return false;
  [list[at], list[at + step]] = [list[at + step], list[at]]; return true;
}
/** Numéro d'une adresse ou d'un texte : « 1234 », « themoviedb.org/list/1234-nom ». */
export const numberIn = text => Number(/^\s*(\d+)\s*$/.exec(text)?.[1] || /\/(\d+)(?:[-/?#]|$)/.exec(text)?.[1] || 0);
/** Mêmes contrôles que l'import des applications : un document refusé par elles n'est jamais envoyé. */
export function problemIn(collections) {
  const seen = new Set();
  for (const collection of collections) {
    if (!collection.id || seen.has(collection.id)) return "Deux collections ont le même identifiant.";
    seen.add(collection.id);
    if (!collection.title?.trim()) return "Une collection n'a pas de titre.";
    const folders = new Set();
    for (const folder of collection.folders || []) {
      if (!folder.id || folders.has(folder.id)) return `Deux dossiers de « ${collection.title} » ont le même identifiant.`;
      folders.add(folder.id);
      if (!folder.title?.trim()) return `Un dossier de « ${collection.title} » n'a pas de titre.`;
      for (const source of folderSources(folder)) {
        const provider = (source.provider || "addon").toLowerCase();
        if (provider === "trakt" ? !(source.traktListId > 0) : provider === "tmdb" ? !source.tmdbSourceType : !(source.addonId && source.type && source.catalogId)) return `Une liste de « ${folder.title} » est incomplète.`;
      }
    }
  }
  return "";
}

/* ---------- Page ---------- */
let draft = null; // gardé si l'on change de page, jusqu'à l'enregistrement
export const forgetDraft = () => { draft = null; };

export function collectionsPage({ h, session, account, alive, failure, group, button, toggle, choice, texts, message, say, onSaved }) {
  if (draft?.session !== session || !draft.dirty.size) draft = newDraft(session);
  const mine = draft, page = h("div", {}), foot = h("div", { class: "actions" });
  const changed = (kind = "collections") => { mine.dirty.add(kind); bar(); };
  let busy = false;
  function bar() {
    foot.replaceChildren(...(mine.dirty.size ? [button("Enregistrer", () => void save(), false), button("Annuler les changements", () => { draft = newDraft(session); onSaved(); })] : []));
    for (const node of foot.children) node.disabled = busy;
  }
  async function save() {
    const problem = problemIn(mine.collections);
    if (problem) { message.replaceChildren(failure(new ApiError(problem))); return; }
    busy = true; bar(); page.inert = true;
    try {
      for (const kind of ["collections", "layout"]) {
        if (!mine.dirty.has(kind)) continue;
        await account.saveCatalogue(session, kind, mine[kind], mine.revisions[kind], (done, all) => { if (alive()) say(`Envoi : ${done} sur ${all}`); });
        mine.revisions[kind]++; mine.dirty.delete(kind);
      }
      draft = null;
      if (alive()) onSaved("Collections enregistrées sur le profil.");
    } catch (error) { if (alive()) message.replaceChildren(failure(error)); }
    busy = false; page.inert = false; bar();
  }
  const small = (label, name, run, off) => { const node = button(label, run); node.classList.add("r-petit"); node.setAttribute("aria-label", name); node.disabled = Boolean(off); return node; };
  const field = (label, value, change, props = {}) => { const input = h("input", { type: "text", maxlength: 500, ...props, onchange: () => change(input.value.trim()) }); input.value = value || ""; return h("label", { class: "r-ligne r-champ" }, h("span", { class: "r-texte" }, texts(label)), input); };
  /** Demande une deuxième pression avant de supprimer. */
  const removal = (label, run) => { const node = button(label, () => { if (node.dataset.sure) run(); else { node.dataset.sure = "1"; node.textContent = `${label} : confirmer`; } }); return node; };
  const go = (...nodes) => { page.replaceChildren(...nodes); bar(); };
  const back = (label, run) => button(`← ${label}`, run);
  /** Lignes déplaçables d'une liste. */
  const rows = (list, title, open, redraw) => list.map((entry, at) => h("div", { class: "r-ligne" }, h("span", { class: "r-texte" }, texts(...title(entry))),
    small("↑", `Monter ${title(entry)[0]}`, () => { moveIn(list, at, -1); changed(); redraw(); }, at === 0), small("↓", `Descendre ${title(entry)[0]}`, () => { moveIn(list, at, 1); changed(); redraw(); }, at === list.length - 1), open(entry, at)));

  function home() {
    const list = ordered(mine);
    go(group("Collections", list.map(({ collection, on }) => {
      const name = rowOf(mine, collection.id)?.custom_title || collection.title, count = collection.folders?.length || 0;
      const shown = h("input", { type: "checkbox", role: "switch", class: "inter", "aria-label": `Afficher ${name}`, onchange: () => { setEnabled(mine, collection.id, shown.checked); bar(); } }); shown.checked = on;
      const move = step => { if (moveCollection(mine, collection.id, step)) home(); };
      return h("div", { class: "r-ligne" }, h("span", { class: "r-texte" }, texts(name, `${count} dossier${count > 1 ? "s" : ""}${collection.pinToTop ? ", épinglée en haut" : ""}`)),
        small("↑", `Monter ${name}`, () => move(-1)), small("↓", `Descendre ${name}`, () => move(1)), small("Modifier", `Modifier ${name}`, () => edit(collection)), shown);
    })), h("div", { class: "actions" }, button("Nouvelle collection", () => { const collection = { id: crypto.randomUUID(), title: "Nouvelle collection", folders: [] }; mine.collections.push(collection); changed(); edit(collection); })));
  }
  function edit(collection) {
    collection.folders ||= [];
    const row = rowOf(mine, collection.id);
    go(back("Toutes les collections", home), group("Collection", field("Nom", row?.custom_title || collection.title, value => { rename(mine, collection, value); bar(); }),
      toggle("Épingler en haut", "Place cette collection avant les autres sur l’accueil.", Boolean(collection.pinToTop), on => { collection.pinToTop = on; changed(); })),
    group("Dossiers", rows(collection.folders, folder => [folder.title, `${folderSources(folder).length} liste(s)`], folder => small("Modifier", `Modifier ${folder.title}`, () => editFolder(collection, folder)), () => edit(collection))),
    h("div", { class: "actions" }, button("Nouveau dossier", () => { const folder = { id: crypto.randomUUID(), title: "Nouveau dossier", tileShape: "poster", sources: [] }; collection.folders.push(folder); changed(); editFolder(collection, folder); }),
      removal("Supprimer la collection", () => { removeCollection(mine, collection.id); home(); })));
  }
  function editFolder(collection, folder) {
    const again = () => editFolder(collection, folder);
    // Une ancienne liste « catalogSources » devient « sources », comme dans l'application.
    const own = () => { if (!folder.sources?.length) folder.sources = folderSources(folder); return folder.sources; };
    const image = value => { if (value && !/^https:\/\/\S+$/.test(value)) { message.replaceChildren(failure(new ApiError("L'adresse doit commencer par https://."))); return; } folder.coverImageUrl = value || null; changed(); };
    go(back(collection.title, () => edit(collection)), group("Dossier", field("Nom", folder.title, value => { folder.title = value; changed(); }), field("Image (adresse https)", folder.coverImageUrl, image, { type: "url", maxlength: 2000 }),
      field("Emoji, sans image", folder.coverEmoji, value => { folder.coverEmoji = value || null; changed(); }, { maxlength: 8 }),
      choice("Forme de la tuile", null, SHAPES, { wide: "landscape" }[folder.tileShape] || folder.tileShape || "poster", value => { folder.tileShape = value; changed(); }),
      toggle("Masquer le titre", null, Boolean(folder.hideTitle), on => { folder.hideTitle = on; changed(); })),
    group("Listes", rows(folderSources(folder).length ? own() : [], source => [source.title || "Liste", describe(source)], (source, at) => small("✕", `Retirer ${source.title || "la liste"}`, () => { folder.sources.splice(at, 1); delete folder.catalogSources; changed(); again(); }), again)),
    adder(source => { own().push(source); changed(); again(); }),
    h("div", { class: "actions" }, removal("Supprimer le dossier", () => { collection.folders = collection.folders.filter(other => other !== folder); changed(); edit(collection); })));
  }
  const describe = source => { const provider = (source.provider || "addon").toLowerCase(); return provider === "tmdb" ? TMDB_TYPES[source.tmdbSourceType]?.[0] || "Découverte TMDB" : provider === "trakt" ? "Liste Trakt" : "Catalogue d’addon"; };

  /** Ajout d'une liste : TMDB, Trakt ou catalogue d'une extension du profil. */
  function adder(add) {
    const select = (label, options) => { const node = h("select", {}, Object.entries(options).map(([value, text]) => h("option", { value }, text))); return [node, h("label", {}, label, node)]; };
    const [kind, kindRow] = select("Type de liste", { ...Object.fromEntries(Object.entries(TMDB_TYPES).map(([id, [name]]) => [id, name])), trakt: "Liste Trakt", addon: "Catalogue d’un addon" });
    const [media, mediaRow] = select("Contenu", { MOVIE: "Films", TV: "Séries" });
    const [catalogue, catalogueRow] = select("Catalogue", {});
    const place = h("input", { type: "text", required: true, placeholder: "Numéro ou adresse" }), placeRow = h("label", {}, "Numéro ou adresse", place), name = h("input", { type: "text", maxlength: 200 }), result = h("div", {});
    let available = [];
    const adapt = async () => {
      const addon = kind.value === "addon";
      place.required = !addon; placeRow.hidden = addon; catalogueRow.hidden = !addon; mediaRow.hidden = addon || ["LIST", "COLLECTION"].includes(kind.value);
      if (!addon || available.length) return;
      // Un catalogue de recherche demande un texte : il ne peut pas remplir un dossier.
      available = (await manifests(session)).flatMap(entry => (entry.manifest?.catalogs || []).filter(c => !(c.extra || []).some(extra => extra.isRequired && extra.name !== "genre") && !(c.extraRequired || []).length)
        .map(c => ({ label: `${entry.name || entry.manifest.name} : ${c.name || c.id} (${c.type === "movie" ? "films" : c.type === "series" ? "séries" : c.type})`, source: { provider: "addon", addonId: entry.manifest.id, type: c.type, catalogId: c.id, title: c.name || c.id } })));
      catalogue.replaceChildren(...available.map((entry, at) => h("option", { value: at }, entry.label)));
      if (!available.length) result.replaceChildren(h("p", { class: "note" }, "Aucun addon de ce profil ne propose de catalogue."));
    };
    kind.addEventListener("change", () => void adapt()); void adapt();
    return h("form", { class: "carte r-ajout", onsubmit: async event => {
      event.preventDefault(); result.replaceChildren();
      try {
        const title = name.value.trim();
        if (kind.value === "addon") { const chosen = available[catalogue.value]; if (chosen) add({ ...chosen.source, title: title || chosen.source.title }); return; }
        const id = numberIn(place.value);
        if (!id) throw new ApiError(kind.value === "trakt" ? "Indiquez le numéro de la liste Trakt." : "Indiquez un numéro TMDB, ou l'adresse de la page sur themoviedb.org.");
        if (kind.value === "trakt") { add({ provider: "trakt", traktListId: id, mediaType: media.value, sortBy: "rank", sortHow: "asc", title: title || "Liste Trakt" }); return; }
        const found = await tmdb(session, `${TMDB_TYPES[kind.value][1]}/${id}`); // vérifie le numéro et donne le nom
        add({ provider: "tmdb", tmdbSourceType: kind.value, tmdbId: id, mediaType: kind.value === "NETWORK" ? "TV" : media.value, sortBy: ["LIST", "COLLECTION"].includes(kind.value) ? "original" : "popularity.desc", title: title || found.name || "Liste" });
      } catch (error) { result.replaceChildren(failure(error)); }
    } }, h("h2", {}, "Ajouter une liste"), kindRow, placeRow, catalogueRow, mediaRow, h("label", {}, "Nom (facultatif)", name), h("button", { class: "bouton doux" }, "Ajouter"), result);
  }
  home();
  return [h("p", { class: "r-note" }, "Les changements partent vers votre profil en une seule fois, avec « Enregistrer ». Les filtres « Découverte TMDB » se règlent dans l’application ; ils sont gardés ici."), page, foot];
}
