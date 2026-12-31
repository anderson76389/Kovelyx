// Kovelyx Web : réseau et règles, sans interface. Les écritures suivent le format des applications.
// La page est servie par le serveur de comptes lui-même : aucun autre site ne reçoit le mot de passe.
export const SERVER = globalThis.location?.origin ?? "";
const TMDB = "https://api.themoviedb.org/3/";
const TRAKT = "https://api.trakt.tv/";
const ALLDEBRID = "https://api.alldebrid.com/";
const VIDEO = /\.(mkv|mp4|m4v|webm|mov|avi|ts|m2ts|mpe?g|wmv|flv)$/i;

export class ApiError extends Error {
  constructor(message, status = 0, code = "") { super(message); this.status = status; this.code = code; }
}

async function getJson(url, options = {}, label = "Le service") {
  let response;
  try {
    response = await fetch(url, { credentials: "omit", cache: "no-store", ...options, signal: options.signal ?? AbortSignal.timeout(25000) });
  } catch (error) {
    if (options.signal?.aborted) throw error;
    throw new ApiError(`${label} ne répond pas, ou refuse les navigateurs.`);
  }
  let data = null;
  try { data = await response.json(); } catch { /* réponse vide ou illisible */ }
  if (!response.ok) throw new ApiError(data?.error || data?.message || `${label} a répondu ${response.status}.`, response.status);
  if (data === null) throw new ApiError(`${label} a envoyé une réponse illisible.`, response.status);
  return { data, headers: response.headers };
}

/* ---------- Compte Kovelyx ---------- */
export class Account {
  constructor(token, store = null) { this.token = token; this.store = store; this.news = false; /* vrai si un autre appareil a changé quelque chose */ }
  static async signIn(email, password) {
    const { data, headers } = await getJson(`${SERVER}/api/auth/sign-in/email`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ email: email.trim(), password }),
    }, "Le serveur de comptes");
    const token = headers.get("set-auth-token") || data.token || "";
    if (token.length < 16) throw new ApiError("Session de connexion invalide.");
    return new Account(token);
  }
  async call(path, body, keepalive = false) {
    const headers = { authorization: `Bearer ${this.token}` };
    if (body) headers["content-type"] = "application/json";
    return (await getJson(SERVER + path, { method: body ? "POST" : "GET", headers, body: body && JSON.stringify(body), keepalive }, "Le serveur de comptes")).data;
  }
  async signOut() {
    try { await this.call("/api/auth/sign-out", {}); } catch { /* la session locale est effacée dans tous les cas */ }
  }
  async me() { return this.call("/v1/me"); }
  async profiles() { return (await this.call("/v1/profiles")).profiles; }
  async verifyPin(profileId, pin) { return this.call("/v1/profile-pin/verify", { profileId, pin }); }
  /** Image de profil : gardée tant que sa version ne change pas. */
  async image(profile, kind) {
    const name = `image:${profile.id}:${kind}`, version = profile[`${kind}Path`];
    const kept = await this.store?.blob(name, version);
    if (kept) return URL.createObjectURL(kept);
    const response = await fetch(`${SERVER}/v1/profile-media?profileId=${profile.id}&kind=${kind}`,
      { credentials: "omit", headers: { authorization: `Bearer ${this.token}` } });
    if (!response.ok) return null;
    const blob = await response.blob();
    await this.store?.setBlob(name, version, blob);
    return URL.createObjectURL(blob);
  }
  /**
   * Réglages, extensions, bibliothèque et progression du profil. Après la première ouverture,
   * le serveur n'envoie que ce qui a changé : une seule requête au lieu d'une dizaine.
   */
  async profileRows(profileId, known = null) {
    const name = `profil:${profileId}`;
    let state = known || await this.store?.get(name), changed = false;
    if (!state?.rows || !Number.isSafeInteger(state.cursor)) state = { cursor: 0, rows: {} };
    for (let resets = 0;;) {
      const page = await this.call(`/v1/sync?profileId=${profileId}&mode=delta&since=${state.cursor}`);
      if (page.syncVersion !== 1) throw new ApiError("Ce serveur Kovelyx est trop ancien pour la version web.");
      if (page.reset) {
        if (resets++) throw new ApiError("La synchronisation a échoué. Rechargez la page.");
        state = { cursor: 0, rows: {} }; continue;
      }
      if (page.items.length && !(page.nextSince > state.cursor)) throw new ApiError("La synchronisation a échoué. Rechargez la page.");
      for (const { category, itemKey, payload, revision, deleted, updatedAt } of page.items) {
        const id = `${category}|${itemKey}`;
        if (state.rows[id]?.revision !== revision) this.news = true;
        state.rows[id] = { category, itemKey, payload, revision, deleted, updatedAt };
        changed = true;
      }
      state.cursor = page.nextSince;
      if (!page.partial) break;
    }
    if (changed) await this.store?.set(name, state);
    return state;
  }
  async profileData(profileId) {
    const state = await this.profileRows(profileId);
    this.news = false;
    return this.derive(profileId, state);
  }
  /** Données de la page, à partir des lignes du compte. */
  async derive(profileId, state) {
    const row = (category, key) => { const found = state.rows[`${category}|${key}`]; return found && !found.deleted ? found : null; };
    const setting = key => row("profile_settings", key)?.payload || {};
    const [collections, layout, access] = await Promise.all([
      this.snapshot(profileId, "collections", row("preferences", "catalogue_collections")?.payload),
      this.snapshot(profileId, "layout", row("preferences", "catalogue_layout")?.payload),
      this.access(profileId, row("profile_settings", "catalogue_access_v1")),
    ]);
    return {
      state, syncedAt: Date.now(),
      catalogue: { collections, layout }, collections: arrangeCollections(collections || [], layout),
      addons: (row("addons", "installed")?.payload?.items || []).filter(item => item.enabled !== false && /^https:\/\//.test(item.url || "")),
      tmdbKey: access.tmdbKey, traktId: access.traktClientId, language: normalizeLanguage(setting("metadata_language_v1").language),
      posters: setting("visual_custom_poster_v1"),
    };
  }
  /** Clés TMDB et Trakt du profil, redemandées seulement si elles ont changé. */
  async access(profileId, row) {
    const none = { tmdbKey: "", traktClientId: "" };
    if (!row) return none;
    const name = `acces:${profileId}`, kept = await this.store?.get(name);
    if (kept?.revision === row.revision && kept.traktClientId !== undefined) return kept;
    try {
      const { tmdbKey = "", traktClientId = "", revision } = await this.call(`/v1/catalogue-access?profileId=${profileId}`);
      await this.store?.set(name, { revision, tmdbKey, traktClientId });
      return { tmdbKey, traktClientId };
    } catch (error) {
      if (error.status === 409) return none;
      throw error;
    }
  }
  /** Relit les changements faits ailleurs, au plus toutes les dix minutes. */
  async refresh(session, force = false) {
    if (!force && Date.now() - session.syncedAt < 600000) return;
    session.syncedAt = Date.now();
    session.state = await this.profileRows(session.profile.id, session.state);
  }
  /** Relit tout ce que la page utilise. Rend vrai si un autre appareil a changé quelque chose. */
  async reload(session, least) {
    if (Date.now() - session.syncedAt < least) return false;
    await this.refresh(session, true);
    if (!this.news) return false;
    const addons = JSON.stringify(session.addons);
    Object.assign(session, await this.derive(session.profile.id, session.state)); this.news = false;
    if (JSON.stringify(session.addons) !== addons) delete session.manifests;
    return true;
  }
  /** Envoie un catalogue par blocs, puis le rend visible d'un coup. Même découpage que CatalogueSnapshotEngine. */
  async saveCatalogue(session, kind, value, revision, progress) {
    const text = JSON.stringify(value), bytes = new TextEncoder().encode(text), parts = splitCatalogue(text), profileId = session.profile.id;
    if (bytes.length > 4000000 || parts.length > 700) throw new ApiError("Les collections dépassent 4 Mo : elles ne peuvent pas être synchronisées.");
    const sha256 = await digest(bytes), id = `preferences|catalogue_${kind}`;
    if (session.state.rows[id]?.payload?.sha256 !== sha256 || session.state.rows[id].deleted) {
      try {
        let next = 0, done = 0;
        await Promise.all(Array.from({ length: 6 }, async () => {
          while (next < parts.length) {
            const index = next++;
            await this.call("/v1/catalogue-chunk", { profileId, category: "catalogues", itemKey: `snapshot:${kind}:${sha256}:${String(index).padStart(6, "0")}`, revision: 0, deleted: false, payload: { index, text: parts[index] } });
            progress?.(++done, parts.length);
          }
        }));
        await this.call("/v1/catalogue-manifest", { profileId, kind, sha256, parts: parts.length, utf8Bytes: bytes.length, revision });
      } catch (error) {
        if (error.status === 409) throw new ApiError("Les collections viennent de changer sur un autre appareil. Annulez les changements, puis recommencez.", 409);
        throw error;
      }
      session.state.rows[id] = { category: "preferences", itemKey: `catalogue_${kind}`, payload: { schema: 1, sha256, parts: parts.length, utf8Bytes: bytes.length }, revision: revision + 1, deleted: false, updatedAt: Date.now() };
      await this.store?.set(`catalogue:${profileId}:${kind}`, { sha256, value });
    }
    session.catalogue = { ...session.catalogue, [kind]: value };
    session.collections = arrangeCollections(session.catalogue.collections || [], session.catalogue.layout);
  }
  /** Ajoute ou retire un titre de la bibliothèque. */
  async saveLibrary(session, item, on) {
    for (let tries = 0; ; tries++) {
      const rows = session.state.rows, found = libraryRows(rows, item);
      if (on === Boolean(found.length)) return;
      const jobs = on ? [{ itemKey: `${item.type}:${item.imdbId || `tmdb:${item.tmdbId}`}`, payload: libraryPayload(item), deleted: false }]
        : found.map(row => ({ itemKey: row.itemKey, payload: { id: row.payload.id, type: row.payload.type }, deleted: true }));
      try {
        for (const job of jobs) {
          const id = `library|${job.itemKey}`;
          const { revision } = await this.call("/v1/sync", { profileId: session.profile.id, category: "library", revision: rows[id]?.revision || 0, ...job });
          rows[id] = { category: "library", ...job, revision, updatedAt: Date.now() };
        }
        return;
      } catch (error) {
        if (error.status !== 409 || tries) throw error;
        await this.refresh(session, true);
      }
    }
  }
  /** Écriture avec révision : jamais par-dessus un changement fait sur un autre appareil. */
  async saveSetting(session, key, payload) {
    const id = `profile_settings|${key}`;
    try {
      const { revision } = await this.call("/v1/sync", { profileId: session.profile.id, category: "profile_settings", itemKey: key, revision: session.state.rows[id]?.revision || 0, deleted: false, payload });
      session.state.rows[id] = { category: "profile_settings", itemKey: key, payload, revision, deleted: false, updatedAt: Date.now() };
    } catch (error) {
      if (error.status === 409) throw new ApiError("Ce réglage vient de changer sur un autre appareil. Rechargez la page, puis recommencez.", 409);
      throw error;
    }
  }
  /** Progression et titres vus, par lots de 25. En cas de conflit, le plus récent gagne. */
  async saveHistory(session, entries, keepalive = false) {
    for (let from = 0; from < entries.length; from += 25) await this.saveBatch(session, entries.slice(from, from + 25), keepalive);
  }
  async saveBatch(session, entries, keepalive) {
    for (let tries = 0; tries < 2; tries++) {
      const rows = session.state.rows, date = item => item.payload.lastUpdatedEpochMs ?? item.payload.markedAtEpochMs;
      const items = entries.filter(entry => {
        const row = rows[`${entry.category}|${entry.itemKey}`];
        if (entry.deleted) return row && !row.deleted;
        return !row || (row.deleted ? row.updatedAt : date(row)) < date(entry);
      }).map(entry => ({ ...entry, revision: rows[`${entry.category}|${entry.itemKey}`]?.revision || 0, deleted: Boolean(entry.deleted) }));
      if (!items.length) return;
      try {
        await this.call("/v1/sync-batch", { profileId: session.profile.id, items }, keepalive);
        for (const item of items) rows[`${item.category}|${item.itemKey}`] = { ...item, revision: item.revision + 1, updatedAt: Date.now() };
        return;
      } catch (error) {
        if (error.status !== 409 || tries) throw error;
        await this.refresh(session, true);
      }
    }
  }
  async snapshot(profileId, kind, head) {
    if (!head) return null;
    if (head.schema !== 1) throw new ApiError("Version de catalogue inconnue.");
    const name = `catalogue:${profileId}:${kind}`, kept = await this.store?.get(name);
    if (kept?.sha256 === head.sha256) return kept.value;
    const parts = [];
    for (let offset = 0; offset !== null;) {
      const page = await this.call(`/v1/sync?profileId=${profileId}&snapshotKind=${kind}&snapshotHash=${head.sha256}&offset=${offset}&limit=25`);
      for (const row of page.items) parts[row.payload.index] = row.payload.text;
      offset = page.nextOffset;
    }
    const text = parts.join("");
    const bytes = new TextEncoder().encode(text);
    if (parts.length !== head.parts || await digest(bytes) !== head.sha256)
      throw new ApiError("Les collections viennent de changer sur un autre appareil. Rechargez la page.");
    const value = JSON.parse(text);
    await this.store?.set(name, { sha256: head.sha256, value });
    return value;
  }
}

/**
 * Copie locale des données du compte, pour ne pas les redemander au serveur.
 * Durable si « Rester connecté » est coché, sinon jusqu'à la fermeture de l'onglet.
 * Elle est facultative : toute erreur de stockage revient à redemander les données.
 */
export class LocalCopy {
  static name = "kovelyx-web";
  constructor(durable) { this.durable = durable && Boolean(globalThis.caches); }
  static async clear() {
    for (const key of Object.keys(sessionStorage)) if (key.startsWith("kovelyx.copie.")) sessionStorage.removeItem(key);
    try { await globalThis.caches?.delete(LocalCopy.name); } catch { /* stockage indisponible */ }
  }
  path(name) { return `${SERVER}/web/copie/${encodeURIComponent(name)}`; }
  async get(name) {
    try {
      if (!this.durable) return JSON.parse(sessionStorage.getItem(`kovelyx.copie.${name}`));
      return await (await (await caches.open(LocalCopy.name)).match(this.path(name)))?.json() ?? null;
    } catch { return null; }
  }
  async set(name, value) {
    try {
      if (!this.durable) sessionStorage.setItem(`kovelyx.copie.${name}`, JSON.stringify(value));
      else await (await caches.open(LocalCopy.name)).put(this.path(name), new Response(JSON.stringify(value)));
    } catch { if (!this.durable) sessionStorage.removeItem(`kovelyx.copie.${name}`); }
  }
  async blob(name, version) {
    if (!this.durable) return null;
    try {
      const found = await (await caches.open(LocalCopy.name)).match(this.path(name));
      return found?.headers.get("x-version") === version ? await found.blob() : null;
    } catch { return null; }
  }
  async setBlob(name, version, blob) {
    if (!this.durable) return;
    try { await (await caches.open(LocalCopy.name)).put(this.path(name), new Response(blob, { headers: { "x-version": version } })); } catch { /* facultatif */ }
  }
}

const digest = async bytes => [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map(b => b.toString(16).padStart(2, "0")).join("");
/** Blocs de 6 000 caractères, sans jamais couper un emoji en deux. */
export function splitCatalogue(text) {
  const parts = [];
  for (let from = 0; from < text.length;) {
    let to = Math.min(from + 6000, text.length);
    if (to < text.length && /[\uD800-\uDBFF]/.test(text[to - 1])) to--;
    parts.push(text.slice(from, to)); from = to;
  }
  return parts;
}

/* ---------- Bibliothèque ---------- */
/** Lignes de la bibliothèque pour ce titre, quel que soit l'identifiant choisi par l'application. */
export function libraryRows(rows, item) {
  const ids = [item.imdbId, `tmdb:${item.tmdbId}`].filter(Boolean), movie = item.type === "movie";
  return Object.values(rows).filter(row => row.category === "library" && !row.deleted && row.payload?.id && (row.payload.type === "movie") === movie
    && (ids.includes(row.payload.id) || (item.imdbId && row.payload.imdbId === item.imdbId)));
}
/** Même forme que LibraryItem ; un champ absent prend la valeur de départ de l'application. */
export function libraryPayload(item, now = Date.now()) {
  return Object.fromEntries(Object.entries({
    id: item.imdbId || `tmdb:${item.tmdbId}`, type: item.type, name: item.name, poster: item.poster, banner: item.backdrop, logo: item.logo,
    description: item.overview?.slice(0, 4000), releaseInfo: item.year, genres: item.genres, imdbId: item.imdbId, tmdbId: item.tmdbId, savedAtEpochMs: now,
  }).filter(([, value]) => value !== null && value !== undefined && value !== ""));
}

export function normalizeLanguage(value) {
  if (!/^[A-Za-z]{2}(-[A-Za-z0-9]+)?$/.test(value || "")) return "fr-FR";
  return value.toLowerCase() === "fr" ? "fr-FR" : value;
}

export function arrangeCollections(collections, layout) {
  const rows = new Map((layout?.items || []).filter(item => item.is_collection).map(item => [item.collection_id, item]));
  return collections.map((collection, index) => {
    const row = rows.get(collection.id);
    return { ...collection, title: row?.custom_title || collection.title, enabled: row?.enabled !== false, order: row?.order ?? 10000 + index };
  }).filter(collection => collection.enabled && collection.folders?.length)
    .sort((a, b) => Number(Boolean(b.pinToTop)) - Number(Boolean(a.pinToTop)) || a.order - b.order);
}

export function folderSources(folder) {
  return folder.sources?.length ? folder.sources : (folder.catalogSources || []).map(source => ({ provider: "addon", ...source }));
}

/* ---------- Catalogues ---------- */
export const image = (path, size = "w342") => path ? `https://image.tmdb.org/t/p/${size}${path}` : null;

export async function tmdb(session, endpoint, query = {}) {
  if (!session.tmdbKey) throw new ApiError("Aucune clé TMDB partagée sur ce profil. Sur PC : Paramètres, TMDB, « Partager mes accès catalogues ».");
  const params = new URLSearchParams({ api_key: session.tmdbKey, language: session.language, ...query });
  return (await getJson(`${TMDB}${endpoint}?${params}`, {}, "TMDB")).data;
}

export function tmdbItem(raw, fallbackType) {
  const type = (raw.media_type || fallbackType) === "tv" ? "series" : "movie";
  const name = raw.title || raw.name || raw.original_title || raw.original_name;
  if (!name || raw.media_type === "person") return null;
  return {
    tmdbId: raw.id, type, name, poster: image(raw.poster_path) || image(raw.backdrop_path, "w780"),
    date: raw.release_date || raw.first_air_date || "", rating: raw.vote_average || 0, votes: raw.vote_count || 0,
  };
}

export function sortItems(items, sortBy) {
  const by = value => [...items].sort((a, b) => value(b) > value(a) ? 1 : value(b) < value(a) ? -1 : 0);
  if (sortBy === "vote_average.desc") return by(item => item.rating);
  if (sortBy === "vote_count.desc") return by(item => item.votes);
  if (sortBy === "primary_release_date.desc" || sortBy === "first_air_date.desc") return by(item => item.date);
  return items;
}

export function discoverQuery(source, page) {
  const kind = source.tmdbSourceType?.toUpperCase();
  const tv = kind === "NETWORK" || ["tv", "series"].includes(source.mediaType?.toLowerCase());
  const f = source.filters || {};
  let sort = source.sortBy || "popularity.desc";
  if (sort === "original") sort = "popularity.desc";
  if (/^(primary_release_date|first_air_date)\./.test(sort)) sort = tv ? "first_air_date.desc" : "primary_release_date.desc";
  const providers = f.withWatchProviders || f.withoutWatchProviders;
  const query = {
    page, sort_by: sort,
    with_companies: kind === "COMPANY" ? source.tmdbId : f.withCompanies, without_companies: f.withoutCompanies,
    with_networks: kind === "NETWORK" ? source.tmdbId : f.withNetworks,
    with_genres: f.withGenres, without_genres: f.withoutGenres,
    "vote_count.gte": f.voteCountGte, "vote_average.gte": f.voteAverageGte, "vote_average.lte": f.voteAverageLte,
    with_original_language: f.withOriginalLanguage, with_origin_country: f.withOriginCountry,
    with_keywords: f.withKeywords, without_keywords: f.withoutKeywords,
    with_watch_providers: f.withWatchProviders, without_watch_providers: f.withoutWatchProviders,
    watch_region: providers ? f.watchRegion || "US" : null,
    with_watch_monetization_types: f.withWatchProviders ? "flatrate|free|ads|rent|buy" : null,
    [tv ? "first_air_date_year" : "year"]: f.year,
    [tv ? "first_air_date.gte" : "primary_release_date.gte"]: f.releaseDateGte,
    [tv ? "first_air_date.lte" : "primary_release_date.lte"]: f.releaseDateLte,
  };
  return { type: tv ? "tv" : "movie", query: Object.fromEntries(Object.entries(query).filter(([, v]) => v !== null && v !== undefined && v !== "")) };
}

/** Liste publique Trakt : mêmes paramètres que TraktPublicListSourceResolver. */
async function loadTraktList(session, source, page) {
  const own = await session.trakt?.headers().catch(() => null); // connecté : les listes privées s'ouvrent aussi
  if (!session.traktId && !own) throw new ApiError("Aucune clé Trakt partagée sur ce profil. Sur PC : Paramètres, Suivi, clés Trakt, puis « Partager mes accès catalogues » dans TMDB.");
  if (!(source.traktListId > 0)) throw new ApiError("Cette liste Trakt n'a pas de numéro.");
  const tv = ["tv", "series", "show"].includes(source.mediaType?.toLowerCase()), kind = tv ? "show" : "movie", limit = 50;
  const query = new URLSearchParams({ extended: "full,images", page, limit, sort_by: traktSort(source.sortBy), sort_how: source.sortHow?.toLowerCase() === "desc" ? "desc" : "asc" });
  let answer;
  try { answer = await getJson(`${TRAKT}lists/${source.traktListId}/items/${kind}?${query}`, { headers: { accept: "application/json", "trakt-api-version": "2", "trakt-api-key": session.traktId, ...(own || {}) } }, "Trakt"); }
  catch (error) {
    if ([401, 403, 404].includes(error.status)) throw new ApiError("Cette liste Trakt est privée ou n'existe plus.");
    if (error.status) throw error;
    throw new ApiError("Trakt ne répond pas à cette page. Réessayez, ou vérifiez la clé Trakt partagée par ce profil.");
  }
  const rows = answer.data, pages = Number(answer.headers.get("x-pagination-page-count")) || (rows.length === limit ? page + 1 : page);
  return { items: rows.map(row => traktItem(row[kind], tv)).filter(Boolean), next: rows.length && page < pages ? page + 1 : null };
}
const traktSort = value => { const sort = value?.trim().toLowerCase(); return ["rank", "added", "title", "released", "runtime", "popularity", "percentage", "votes"].includes(sort) ? sort : "rank"; };
export function traktItem(raw, tv) {
  if (!raw?.title || !(raw.ids?.tmdb || raw.ids?.imdb)) return null;
  const picture = raw.images?.poster?.[0] || raw.images?.fanart?.[0];
  return { ...(raw.ids.tmdb ? { tmdbId: raw.ids.tmdb } : { id: raw.ids.imdb }), type: tv ? "series" : "movie", name: raw.title,
    poster: picture ? picture.replace(/^(https?:)?(\/\/)?/, "https://") : null, date: raw.released || raw.first_aired || String(raw.year || ""), rating: raw.rating || 0, votes: raw.votes || 0 };
}

/** Une page d'une source : { items, next } où next est la page suivante ou null. */
export async function loadSource(session, source, page = 1) {
  const provider = (source.provider || "addon").toLowerCase();
  if (provider === "trakt") return loadTraktList(session, source, page);
  if (provider !== "tmdb") return loadAddonCatalog(session, source, page);
  const kind = source.tmdbSourceType?.toUpperCase();
  const media = ["tv", "series"].includes(source.mediaType?.toLowerCase()) ? "tv" : "movie";
  const unique = items => [...new Map(items.filter(Boolean).map(item => [`${item.type}:${item.tmdbId}`, item])).values()];
  if (kind === "LIST") {
    const data = await tmdb(session, `list/${source.tmdbId}`, { page });
    const items = unique((data.items || []).map(raw => tmdbItem(raw)));
    return { items: sortItems(items, source.sortBy), next: items.length && page < (data.total_pages || 1) ? page + 1 : null };
  }
  if (kind === "COLLECTION") {
    const data = await tmdb(session, `collection/${source.tmdbId}`);
    return { items: sortItems(unique((data.parts || []).map(raw => tmdbItem(raw, "movie"))), source.sortBy), next: null };
  }
  if (kind === "PERSON" || kind === "DIRECTOR") {
    const data = await tmdb(session, `person/${source.tmdbId}/combined_credits`);
    const credits = kind === "DIRECTOR" ? (data.crew || []).filter(raw => raw.job === "Director") : data.cast || [];
    return { items: sortItems(unique(credits.filter(raw => raw.media_type === media).map(raw => tmdbItem(raw, media))), source.sortBy), next: null };
  }
  const { type, query } = discoverQuery(source, page);
  const data = await tmdb(session, `discover/${type}`, query);
  return { items: unique((data.results || []).map(raw => tmdbItem(raw, type))), next: page < Math.min(data.total_pages || 1, 500) ? page + 1 : null };
}

export async function search(session, text) {
  const data = await tmdb(session, "search/multi", { query: text });
  return (data.results || []).filter(raw => raw.media_type !== "person").map(raw => tmdbItem(raw)).filter(Boolean);
}

/* ---------- Extensions par lien ---------- */
export function addonUrl(manifestUrl, path) {
  const url = new URL(manifestUrl);
  url.pathname = url.pathname.replace(/\/manifest\.json$/, "") + path;
  return url.href;
}

export async function manifests(session) {
  session.manifests ??= Promise.all(session.addons.map(async addon => {
    try { return { ...addon, manifest: (await getJson(addon.url, {}, addon.name || "L'extension")).data }; }
    catch (error) { return { ...addon, error: error.message }; }
  }));
  return session.manifests;
}

async function loadAddonCatalog(session, source, page) {
  const active = (await manifests(session)).filter(addon => addon.manifest);
  const has = addon => addon.manifest.catalogs?.some(c => c.type === source.type && (c.id === source.catalogId || c.id === source.catalogId?.split(",")[0]));
  const addon = active.find(a => a.manifest.id === source.addonId && has(a)) || active.find(has);
  if (!addon) throw new ApiError("L'extension de cette liste n'est pas installée sur ce profil, ou ne répond pas au navigateur.");
  const skip = (page - 1) * 100;
  const extra = [source.genre && source.genre.toLowerCase() !== "none" && `genre=${encodeURIComponent(source.genre)}`, skip && `skip=${skip}`].filter(Boolean).join("&");
  const { data } = await getJson(addonUrl(addon.url, `/catalog/${encodeURIComponent(source.type)}/${encodeURIComponent(source.catalogId.split(",")[0])}${extra ? `/${extra}` : ""}.json`), {}, addon.name || "L'extension");
  const items = (data.metas || []).map(meta => ({ id: meta.id, type: meta.type, name: meta.name, poster: /^https?:/.test(meta.poster || "") ? meta.poster.replace(/^http:/, "https:") : null, date: String(meta.releaseInfo || "") }));
  return { items, next: items.length >= 100 ? page + 1 : null };
}

/** Fiche commune, à partir d'un titre TMDB ou d'un identifiant d'extension. */
export async function details(session, item) {
  let { tmdbId } = item;
  const type = item.type === "movie" ? "movie" : "tv";
  if (!tmdbId && /^tmdb:\d+$/.test(item.id || "")) tmdbId = Number(item.id.slice(5));
  if (!tmdbId && /^tt\d+$/.test(item.id || "")) {
    const found = await tmdb(session, `find/${item.id}`, { external_source: "imdb_id" });
    tmdbId = found[type === "movie" ? "movie_results" : "tv_results"]?.[0]?.id;
  }
  if (!tmdbId) throw new ApiError("Ce titre n'a pas de fiche TMDB. Il n'est pas encore pris en charge sur le web.");
  const data = await tmdb(session, `${type}/${tmdbId}`, { append_to_response: "external_ids,images", include_image_language: `${session.language.slice(0, 2)},en,null` });
  const logos = (data.images?.logos || []).filter(entry => !/\.svg$/i.test(entry.file_path)), logo = logos.find(entry => entry.iso_639_1 === session.language.slice(0, 2)) || logos.find(entry => entry.iso_639_1 === "en") || logos[0];
  return {
    tmdbId, type: type === "movie" ? "movie" : "series", name: data.title || data.name, overview: data.overview,
    poster: image(data.poster_path), backdrop: image(data.backdrop_path, "w1280"), logo: image(logo?.file_path, "w500"),
    language: data.original_language || "", year: (data.release_date || data.first_air_date || "").slice(0, 4), rating: data.vote_average,
    genres: (data.genres || []).map(genre => genre.name), runtime: data.runtime,
    imdbId: data.external_ids?.imdb_id || data.imdb_id || null,
    seasons: (data.seasons || []).filter(season => season.episode_count).map(season => ({ number: season.season_number, name: season.name })),
  };
}

const episodeRow = (season, e) => ({ season, number: e.episode_number, name: e.name, overview: e.overview || "", still: image(e.still_path, "w300"), date: e.air_date || "" });
export async function episodes(session, tmdbId, season) {
  return ((await tmdb(session, `tv/${tmdbId}/season/${season}`)).episodes || []).map(e => episodeRow(season, e));
}
/** Tous les épisodes d'une série, vingt saisons par requête, les épisodes spéciaux à la fin. */
export async function allEpisodes(session, item) {
  const numbers = item.seasons.map(season => season.number).sort((a, b) => (a || Infinity) - (b || Infinity)), result = [];
  for (let from = 0; from < numbers.length; from += 20) {
    const part = numbers.slice(from, from + 20);
    const data = await tmdb(session, `tv/${item.tmdbId}`, { append_to_response: part.map(number => `season/${number}`).join(",") });
    for (const number of part) result.push(...(data[`season/${number}`]?.episodes || []).map(e => episodeRow(number, e)));
  }
  return result;
}

/** Interroge chaque extension ; onResult reçoit { addon, streams } ou { addon, error }, et onStart la liste interrogée. */
export async function streams(session, type, id, onResult, onStart = () => {}) {
  const addons = (await manifests(session)).filter(addon => !addon.manifest || supportsStream(addon.manifest, type, id));
  const title = addon => addon.name || addon.manifest?.name || "Extension", key = addon => addon.manifest?.id || addon.url;
  onStart(addons.map(addon => ({ id: key(addon), label: title(addon) })));
  await Promise.all(addons.map(async addon => {
    const name = title(addon), source = key(addon);
    if (!addon.manifest) return onResult({ addon: name, id: source, error: addon.error });
    try {
      const { data } = await getJson(addonUrl(addon.url, `/stream/${type}/${encodeURIComponent(id)}.json`), { signal: AbortSignal.timeout(45000) }, name);
      return onResult({ addon: name, id: source, logo: /^https:/.test(addon.manifest.logo || "") ? addon.manifest.logo : "", streams: (data.streams || []).filter(stream => stream.infoHash || /^https?:\/\//.test(stream.url || "")) });
    } catch (error) { return onResult({ addon: name, id: source, error: error instanceof ApiError ? error.message : `${name} est trop long à répondre.` }); }
  }));
}

/** Sous-titres proposés par les extensions, dans leur ordre d'arrivée. */
export async function addonSubtitles(session, type, id, onResult) {
  await Promise.all((await manifests(session)).map(async addon => {
    if (!addon.manifest || !supports(addon.manifest, ["subtitles", "subtitle"], type, id)) return;
    const name = addon.name || addon.manifest.name || "Extension";
    try {
      const { data } = await getJson(addonUrl(addon.url, `/subtitles/${type}/${encodeURIComponent(id)}.json`), { signal: AbortSignal.timeout(10000) }, name);
      onResult(name, data.subtitles || []);
    } catch { /* une extension muette ne bloque pas les autres */ }
  }));
}

export const supportsStream = (manifest, type, id) => supports(manifest, ["stream"], type, id);
function supports(manifest, names, type, id) {
  const matches = (types, prefixes) => (!types || types.includes(type)) && (!prefixes?.length || prefixes.some(prefix => id.startsWith(prefix)));
  return (manifest.resources || []).some(resource => typeof resource === "string"
    ? names.includes(resource) && matches(manifest.types, manifest.idPrefixes)
    : names.includes(resource.name) && matches(resource.types || manifest.types, resource.idPrefixes || manifest.idPrefixes));
}

/* ---------- Compatibilité du navigateur ---------- */
const element = () => document.createElement("video");
/** can(type) : même règle que canPlayType, remplaçable dans les tests. */
export function compatibility(name, can = type => element().canPlayType(type) !== "") {
  const text = (name || "").replace(/[._]/g, " ");
  const reasons = [];
  let sound = ""; // Dolby et DTS : lisibles si l'hébergeur laisse la page décoder le fichier (pistes.js)
  if (/\btruehd\b/i.test(text)) reasons.push("son TrueHD");
  else if (/\bdts(-?hd)?\b/i.test(text)) sound = "DTS";
  else if (/\b(ddp?a?|dd\+|e-?ac-?3|ac-?3|atmos)(\s?[257]\s?[01])?(?![a-z])/i.test(text) && !can('audio/mp4; codecs="ec-3"')) sound = "Dolby";
  if (/\b(hevc|[hx]\s?265)\b/i.test(text) && !can('video/mp4; codecs="hvc1.1.6.L120.B0"')) reasons.push("vidéo HEVC");
  if (/\bav1\b/i.test(text) && !can('video/mp4; codecs="av01.0.08M.08"')) reasons.push("vidéo AV1");
  const file = (name || "").trim();
  if (/\.(avi|wmv|flv|ts|m2ts|mpe?g)\b/i.test(file)) reasons.push("format de fichier ancien");
  else if (/\.mkv\b/i.test(file) && !can('video/x-matroska; codecs="avc1.640028"') && !can("video/x-matroska")) reasons.push("fichier MKV");
  if (reasons.length) return { level: 2, label: `Illisible ici : ${reasons.join(", ")}` };
  if (sound) return { level: 1.5, label: `À essayer : son ${sound}` };
  return /\.(mp4|m4v|webm)\b/i.test(file) || /\b(aac|opus)\b/i.test(text)
    ? { level: 0, label: "Devrait marcher" } : { level: 1, label: "À essayer" };
}

export const streamName = stream => stream.behaviorHints?.filename || [stream.name, stream.title || stream.description].filter(Boolean).join("\n");

/** Ce que ce navigateur sait lire, pour la page Avancé. */
export function browserSupport(can = type => element().canPlayType(type) !== "") {
  return {
    "Vidéo H.264": can('video/mp4; codecs="avc1.640028"'), "Vidéo HEVC (H.265)": can('video/mp4; codecs="hvc1.1.6.L120.B0"'),
    "Vidéo AV1": can('video/mp4; codecs="av01.0.08M.08"'), "Fichiers MKV": can('video/x-matroska; codecs="avc1.640028"') || can("video/x-matroska"),
    "Son AAC": can('audio/mp4; codecs="mp4a.40.2"'), "Son Dolby (AC3, E-AC3)": can('audio/mp4; codecs="ec-3"'), "Son DTS": can('audio/mp4; codecs="dtsc"'),
  };
}

/* ---------- AllDebrid ---------- */
export class AllDebrid {
  constructor(key) { this.key = key; }
  async call(endpoint, fields = []) {
    const version = endpoint === "magnet/status" ? "v4.1" : "v4";
    const { data } = await getJson(`${ALLDEBRID}${version}/${endpoint}`, {
      method: "POST", headers: { authorization: `Bearer ${this.key}` }, body: new URLSearchParams(fields),
    }, "AllDebrid");
    if (data.status !== "success") {
      const code = data.error?.code || "";
      throw new ApiError(/^AUTH_/.test(code) ? "Clé AllDebrid refusée." : `AllDebrid : ${data.error?.message || code}`, 0, code);
    }
    return data.data;
  }
  async validate() { return (await this.call("user")).user; }
  async cloud() {
    const ready = (await this.call("magnet/status")).magnets.filter(magnet => magnet.statusCode === 4);
    const result = [];
    for (let i = 0; i < ready.length; i += 10) {
      const batch = ready.slice(i, i + 10);
      const { magnets } = await this.call("magnet/files", batch.map(magnet => ["id[]", magnet.id]));
      for (const magnet of batch) {
        const found = magnets.find(entry => String(entry.id) === String(magnet.id));
        const files = videoFiles(flatten(found?.files || []));
        if (files.length) result.push({ name: magnet.filename, files });
      }
    }
    return result.sort((a, b) => a.name.localeCompare(b.name));
  }
  /** Comme les applications : le lien est ajouté au compte, et lu seulement s'il est déjà prêt. */
  async resolve(stream, episode) {
    const hash = String(stream.infoHash).toLowerCase();
    if (!/^([0-9a-f]{40}|[a-z2-7]{32})$/.test(hash)) throw new ApiError("Lien torrent invalide.");
    const [magnet] = (await this.call("magnet/upload", [["magnets[]", `magnet:?xt=urn:btih:${hash}`]])).magnets;
    if (magnet.error) throw new ApiError("AllDebrid a refusé ce lien.");
    if (!magnet.ready) throw new ApiError("Ce fichier n'est pas encore prêt chez AllDebrid. Essayez un autre lien.");
    const { magnets } = await this.call("magnet/files", [["id[]", magnet.id]]);
    const file = pickFile(flatten(magnets[0]?.files || []), stream, episode);
    if (!file) throw new ApiError("Aucune vidéo correspondante dans ce lien.");
    return this.unlock(file);
  }
  async unlock(file) {
    let data = await this.call("link/unlock", [["link", file.link]]);
    for (let tries = 0; !data.link && data.delayed && tries < 3; tries++) {
      await new Promise(done => setTimeout(done, 5000));
      const waiting = await this.call("link/delayed", [["id", data.delayed]]);
      if (waiting.status === 3) break;
      if (waiting.status === 2) data = { ...data, link: waiting.link };
    }
    if (!/^https?:\/\//.test(data.link || "")) throw new ApiError("Le lien n'est pas prêt chez AllDebrid.");
    return { url: data.link, name: data.filename || file.path.split("/").pop() };
  }
}

export function flatten(files, prefix = "") {
  return files.flatMap(item => {
    const path = prefix ? `${prefix}/${item.n}` : item.n || "";
    return Array.isArray(item.e) ? flatten(item.e, path) : [{ path, size: item.s || 0, link: item.l || "" }];
  });
}
export const videoFiles = files => files.filter(file => file.link && VIDEO.test(file.path));

export function pickFile(files, stream, episode) {
  const videos = videoFiles(files);
  const wanted = stream.behaviorHints?.filename;
  const named = wanted && videos.find(file => file.path.split("/").pop() === wanted);
  if (named) return named;
  if (episode) {
    const s = Number(episode.season), e = Number(episode.number);
    const pattern = new RegExp(`(?:s0*${s}[ ._-]*e0*${e}|(?:^|[^0-9])${s}x0*${e})(?![0-9])`, "i");
    const match = videos.filter(file => pattern.test(file.path.split("/").pop()));
    // Jamais un épisode au hasard dans un pack.
    if (match.length) return match.sort((a, b) => b.size - a.size)[0];
    return videos.length === 1 ? videos[0] : null;
  }
  return [...videos].sort((a, b) => b.size - a.size)[0] || null;
}
