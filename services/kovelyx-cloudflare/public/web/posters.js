// Affiches personnalisées : mêmes règles que CustomPosterUrlResolver dans les applications.
export const POSTER_SCREENS = { continue_watching: "Continuer à regarder", collections: "Collections", library: "Bibliothèque", search: "Recherche", details: "Page de détails" };
const FAMILY = ["ratingposterdb.com", "aioratings.com", "top-posters.com", "btttr.cc"];

export function posterIds(item) {
  const id = item.tmdbId ? `tmdb:${item.tmdbId}` : item.id || "";
  const ids = { id, imdb: item.imdbId || "", tmdb: "", tvdb: "", kitsu: "", anilist: "", mal: "", anidb: "" };
  const match = /^(tmdb|tvdb|kitsu|anilist|mal|anidb):(.+)$/.exec(id);
  if (match) ids[match[1]] = match[2]; else if (id.startsWith("tt")) ids.imdb ||= id;
  return ids;
}

export function resolvePoster(rawPattern, ids, type, shape = "poster") {
  if (!rawPattern?.trim()) return null;
  const pattern = rawPattern.trim().replace(/%7B/gi, "{").replace(/%7D/gi, "}").replace(/%7C/gi, "|");
  if (!/\{[a-z_]+[|?]?/.test(pattern)) return pattern;
  const prefix = type === "movie" ? "movie" : "series";
  const fill = text => {
    const [, space, raw] = /^([^:]+):(.+)$/.exec(ids.id) || [null, ids.id.startsWith("tt") ? "imdb" : "unknown", ids.id];
    const values = {
      id: ids.id, id_type: space, typed_id: ["tmdb", "tvdb"].includes(space) ? `${prefix}-${raw}` : raw, type: prefix, shape,
      imdb_id: ids.imdb, tmdb_id: ids.tmdb, tvdb_id: ids.tvdb, kitsu_id: ids.kitsu, anilist_id: ids.anilist, mal_id: ids.mal, anidb_id: ids.anidb,
    };
    let missing = false;
    const url = text.replace(/\{([a-z_]+(?:\|[a-z_]+)*)(\?)?\}/g, (token, names, optional) => {
      const keys = names.split("|");
      if (keys.length === 1 && !(names in values)) return token;
      const value = keys.map(key => values[key]).find(Boolean) || "";
      if (!value && !optional) missing = true;
      return value;
    });
    return missing ? null : url;
  };
  const direct = fill(pattern);
  if (direct || !FAMILY.some(host => pattern.includes(host))) return direct;
  // Services de type RPDB : autre identifiant quand le premier manque.
  const has = name => pattern.includes(`{${name}_id}`);
  const swap = (from, to, replace) => ids[to] && fill(replace(pattern.replace(`/${from}/`, `/${to}/`)));
  if (has("imdb")) {
    return swap("imdb", "tmdb", text => text.replace("{imdb_id}", `${prefix}-${ids.tmdb}`)) ||
      swap("imdb", "tvdb", text => text.replace("{imdb_id}", `${prefix}-${ids.tvdb}`)) || null;
  }
  for (const [from, other] of [["tmdb", "tvdb"], ["tvdb", "tmdb"]]) {
    if (!has(from)) continue;
    return swap(from, "imdb", text => text.replace(`${prefix}-{${from}_id}`, ids.imdb).replace(`{${from}_id}`, ids.imdb)) ||
      swap(from, other, text => text.replace(`{${from}_id}`, ids[other])) || null;
  }
  return null;
}

/** Réglage synchronisé « visual_custom_poster_v1 » : modèle d'adresse et écrans concernés. */
export function posterFor(setting, screen, item) {
  if (!setting?.pattern) return item.poster;
  // Comme dans les applications, une liste vide veut dire partout.
  const everywhere = setting.allScreens || !setting.screens?.length;
  if (!everywhere && !setting.screens.includes(screen)) return item.poster;
  const url = resolvePoster(setting.pattern, posterIds(item), item.type);
  return url && /^https:\/\//.test(url) ? url : item.poster;
}

/* ---------- BTTR : mêmes adresses que l'import de Ma-Collection ---------- */
export function buildBttr({ genre = true, rating = true, quality = false, age = false, language = "fr", source = "" } = {}) {
  let modifiers = !genre && !rating ? "n" : (genre ? "" : "r") + (rating ? "" : "g");
  modifiers += (quality ? "q" : "") + (age ? "a" : "");
  const query = [language !== "en" && `lang=${language}`, source && `rs=${source}`].filter(Boolean).join("&");
  return `https://btttr.cc/poster${modifiers && `-${modifiers}`}/imdb/poster-default/{imdb_id}.jpg${query && `?${query}`}`;
}
export function parseBttr(pattern) {
  const match = /^https:\/\/btttr\.cc\/poster(?:-([nrgqa]+))?\/imdb\/poster-default\/(?:\{|%7B)imdb_id(?:\}|%7D)\.jpg(?:\?(.*))?$/i.exec(pattern || "");
  if (!match) return null;
  const flags = match[1] || "", query = new URLSearchParams(match[2] || "");
  return {
    genre: !/[nr]/.test(flags), rating: !/[ng]/.test(flags), quality: flags.includes("q"), age: flags.includes("a"),
    language: query.get("lang") || "en", source: query.get("rs") || "",
  };
}
