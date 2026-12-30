// Kovelyx Web : réseau et règles, sans interface. Presque en lecture seule côté compte :
// seuls les réglages d'affiches et de langue changés dans Paramètres sont écrits.
// La page est servie par le serveur de comptes lui-même : aucun autre site ne reçoit le mot de passe.
export const SERVER = globalThis.location?.origin ?? "";
const TMDB = "https://api.themoviedb.org/3/";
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
  constructor(token) { this.token = token; }
  static async signIn(email, password) {
    const { data, headers } = await getJson(`${SERVER}/api/auth/sign-in/email`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ email: email.trim(), password }),
    }, "Le serveur de comptes");
    const token = headers.get("set-auth-token") || data.token || "";
    if (token.length < 16) throw new ApiError("Session de connexion invalide.");
    return new Account(token);
  }
  async call(path, body) {
    const headers = { authorization: `Bearer ${this.token}` };
    if (body) headers["content-type"] = "application/json";
    return (await getJson(SERVER + path, { method: body ? "POST" : "GET", headers, body: body && JSON.stringify(body) }, "Le serveur de comptes")).data;
  }
  async signOut() {
    try { await this.call("/api/auth/sign-out", {}); } catch { /* la session locale est effacée dans tous les cas */ }
  }
  async me() { return this.call("/v1/me"); }
  async profiles() { return (await this.call("/v1/profiles")).profiles; }
  async verifyPin(profileId, pin) { return this.call("/v1/profile-pin/verify", { profileId, pin }); }
  async image(profileId, kind) {
    const response = await fetch(`${SERVER}/v1/profile-media?profileId=${profileId}&kind=${kind}`,
      { credentials: "omit", headers: { authorization: `Bearer ${this.token}` } });
    return response.ok ? URL.createObjectURL(await response.blob()) : null;
  }
  async profileData(profileId) {
    const [settings, first, access, theme] = await Promise.all([
      this.call(`/v1/sync?profileId=${profileId}&mode=collection-settings`),
      // Les catégories arrivent par ordre alphabétique : « addons » est toujours en tête.
      this.call(`/v1/sync?profileId=${profileId}&limit=5`),
      this.call(`/v1/catalogue-access?profileId=${profileId}`).catch(error => {
        if (error.status === 409) return { present: false };
        throw error;
      }),
      // Le thème est décoratif : son absence ne doit pas bloquer le profil.
      this.setting(profileId, "visual_theme_v1").catch(() => null),
    ]);
    const rows = settings.items.filter(row => !row.deleted);
    const addons = first.items.find(row => row.category === "addons" && row.itemKey === "installed" && !row.deleted);
    const setting = key => settings.items.find(row => row.category === "profile_settings" && row.itemKey === key);
    const stored = key => ({ revision: setting(key)?.revision || 0, payload: (!setting(key)?.deleted && setting(key)?.payload) || {} });
    const language = stored("metadata_language_v1"), posters = stored("visual_custom_poster_v1");
    const [collections, layout] = await Promise.all([
      this.snapshot(profileId, "collections", rows), this.snapshot(profileId, "layout", rows),
    ]);
    return {
      collections: arrangeCollections(collections || [], layout),
      addons: (addons?.payload?.items || []).filter(item => item.enabled !== false && /^https:\/\//.test(item.url || "")),
      tmdbKey: access.tmdbKey || "",
      language: normalizeLanguage(language.payload.language),
      settings: { metadata_language_v1: language, visual_custom_poster_v1: posters },
      posters: posters.payload,
      theme: { name: theme?.payload?.selected_theme?.value || "", amoled: theme?.payload?.amoled_enabled?.value === true },
    };
  }
  /** Une seule ligne de réglage, sans relire l'historique du profil (5 = profile_settings). */
  async setting(profileId, key) {
    const before = [...new TextEncoder().encode(key.slice(0, -1))].map(b => b.toString(16).padStart(2, "0")).join("");
    const page = await this.call(`/v1/sync?profileId=${profileId}&profileCursor=5-${before}&limit=1`);
    return page.items.find(row => row.category === "profile_settings" && row.itemKey === key && !row.deleted) || null;
  }
  /** Écriture avec révision : jamais par-dessus un changement fait sur un autre appareil. */
  async saveSetting(session, key, payload) {
    const current = session.settings[key];
    try {
      const { revision } = await this.call("/v1/sync", { profileId: session.profile.id, category: "profile_settings", itemKey: key, revision: current.revision, deleted: false, payload });
      session.settings[key] = { revision, payload };
    } catch (error) {
      if (error.status === 409) throw new ApiError("Ce réglage vient de changer sur un autre appareil. Rechargez la page, puis recommencez.", 409);
      throw error;
    }
  }
  async snapshot(profileId, kind, rows) {
    const head = rows.find(row => row.category === "preferences" && row.itemKey === `catalogue_${kind}`)?.payload;
    if (!head) return null;
    if (head.schema !== 1) throw new ApiError("Version de catalogue inconnue.");
    const parts = [];
    for (let offset = 0; offset !== null;) {
      const page = await this.call(`/v1/sync?profileId=${profileId}&snapshotKind=${kind}&snapshotHash=${head.sha256}&offset=${offset}&limit=25`);
      for (const row of page.items) parts[row.payload.index] = row.payload.text;
      offset = page.nextOffset;
    }
    const text = parts.join("");
    const bytes = new TextEncoder().encode(text);
    const digest = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map(b => b.toString(16).padStart(2, "0")).join("");
    if (parts.length !== head.parts || digest !== head.sha256)
      throw new ApiError("Les collections viennent de changer sur un autre appareil. Rechargez la page.");
    return JSON.parse(text);
  }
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

/** Une page d'une source : { items, next } où next est la page suivante ou null. */
export async function loadSource(session, source, page = 1) {
  const provider = (source.provider || "addon").toLowerCase();
  if (provider === "trakt") throw new ApiError("Les listes Trakt ne sont pas encore prises en charge sur le web.");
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
  const data = await tmdb(session, `${type}/${tmdbId}`, { append_to_response: "external_ids" });
  return {
    tmdbId, type: type === "movie" ? "movie" : "series", name: data.title || data.name, overview: data.overview,
    poster: image(data.poster_path), backdrop: image(data.backdrop_path, "w1280"),
    year: (data.release_date || data.first_air_date || "").slice(0, 4), rating: data.vote_average,
    genres: (data.genres || []).map(genre => genre.name), runtime: data.runtime,
    imdbId: data.external_ids?.imdb_id || data.imdb_id || null,
    seasons: (data.seasons || []).filter(season => season.episode_count).map(season => ({ number: season.season_number, name: season.name })),
  };
}

export async function episodes(session, tmdbId, season) {
  return ((await tmdb(session, `tv/${tmdbId}/season/${season}`)).episodes || [])
    .map(e => ({ season, number: e.episode_number, name: e.name, still: image(e.still_path, "w300"), date: e.air_date || "" }));
}

/** Interroge chaque extension ; onResult reçoit { addon, streams } ou { addon, error }. */
export async function streams(session, type, id, onResult) {
  await Promise.all((await manifests(session)).map(async addon => {
    const name = addon.name || addon.manifest?.name || "Extension";
    if (!addon.manifest) return onResult({ addon: name, error: addon.error });
    if (!supportsStream(addon.manifest, type, id)) return undefined;
    try {
      const { data } = await getJson(addonUrl(addon.url, `/stream/${type}/${encodeURIComponent(id)}.json`), { signal: AbortSignal.timeout(45000) }, name);
      return onResult({ addon: name, streams: (data.streams || []).filter(stream => stream.infoHash || /^https?:\/\//.test(stream.url || "")) });
    } catch (error) { return onResult({ addon: name, error: error instanceof ApiError ? error.message : `${name} est trop long à répondre.` }); }
  }));
}

export function supportsStream(manifest, type, id) {
  const matches = (types, prefixes) => (!types || types.includes(type)) && (!prefixes?.length || prefixes.some(prefix => id.startsWith(prefix)));
  return (manifest.resources || []).some(resource => typeof resource === "string"
    ? resource === "stream" && matches(manifest.types, manifest.idPrefixes)
    : resource.name === "stream" && matches(resource.types || manifest.types, resource.idPrefixes || manifest.idPrefixes));
}

/* ---------- Compatibilité du navigateur ---------- */
const element = () => document.createElement("video");
/** can(type) : même règle que canPlayType, remplaçable dans les tests. */
export function compatibility(name, can = type => element().canPlayType(type) !== "") {
  const text = (name || "").replace(/[._]/g, " ");
  const reasons = [];
  if (/\b(dts|dts-?hd|truehd)\b/i.test(text)) reasons.push("son DTS ou TrueHD");
  else if (/\b(ddp?a?|dd\+|e-?ac-?3|ac-?3|atmos)(\s?[257]\s?[01])?(?![a-z])/i.test(text) && !can('audio/mp4; codecs="ec-3"')) reasons.push("son Dolby");
  if (/\b(hevc|[hx]\s?265)\b/i.test(text) && !can('video/mp4; codecs="hvc1.1.6.L120.B0"')) reasons.push("vidéo HEVC");
  if (/\bav1\b/i.test(text) && !can('video/mp4; codecs="av01.0.08M.08"')) reasons.push("vidéo AV1");
  const file = (name || "").trim();
  if (/\.(avi|wmv|flv|ts|m2ts|mpe?g)\b/i.test(file)) reasons.push("format de fichier ancien");
  else if (/\.mkv\b/i.test(file) && !can('video/x-matroska; codecs="avc1.640028"') && !can("video/x-matroska")) reasons.push("fichier MKV");
  if (reasons.length) return { level: 2, label: `Illisible ici : ${reasons.join(", ")}` };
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
