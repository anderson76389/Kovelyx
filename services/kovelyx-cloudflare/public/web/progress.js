// Reprise de lecture : mêmes clés et mêmes seuils que WatchProgressRules dans les applications.
const PLACEHOLDER = 121000; // En dessous, c'est une vidéo d'attente du débrideur, pas le film.
const DONE = 0.9;

export const progressKey = (id, season, episode) => (season != null && episode != null ? `${id}_s${season}e${episode}` : id).slice(0, 200);
export const isDone = ({ lastPositionMs, durationMs, isCompleted, progressPercent }) =>
  isCompleted || progressPercent >= DONE * 100 || (durationMs >= PLACEHOLDER && lastPositionMs / durationMs >= DONE);
export const fraction = entry => entry.progressPercent != null ? entry.progressPercent / 100 : entry.durationMs > 0 ? Math.min(1, entry.lastPositionMs / entry.durationMs) : 0;

const entries = rows => Object.values(rows).filter(row => row.category === "watch_progress" && !row.deleted && row.payload?.parentMetaId).map(row => row.payload);
const titleIds = item => [item.imdbId, `tmdb:${item.tmdbId}`].filter(Boolean);
const sameEpisode = (entry, episode) => episode
  ? entry.seasonNumber === Number(episode.season) && entry.episodeNumber === Number(episode.number) : entry.seasonNumber == null;

export function findProgress(rows, item, episode) {
  const ids = titleIds(item);
  return entries(rows).filter(entry => ids.includes(entry.parentMetaId) && sameEpisode(entry, episode))
    .sort((a, b) => b.lastUpdatedEpochMs - a.lastUpdatedEpochMs)[0] || null;
}
export function isWatched(rows, item, episode) {
  const progress = findProgress(rows, item, episode);
  if (progress && isDone(progress)) return true;
  const types = item.type === "movie" ? ["movie", "film"] : ["series", "show", "tv", "tvshow", "anime"];
  const at = episode ? `${Number(episode.season)}:${Number(episode.number)}` : "-1:-1";
  return titleIds(item).some(id => types.some(type => { const row = rows[`watched_items|${type}:${id}:${at}`]; return row && !row.deleted; }));
}
/** Un titre par film ou série, du plus récent au plus ancien ; un film fini disparaît. */
export const nextKey = entry => `${entry.parentMetaId.trim()}|${entry.seasonNumber ?? -1}|${entry.episodeNumber ?? -1}`;
export function continueWatching(rows, dismissed = [], limit = 20) {
  const newest = new Map();
  // Un épisode marqué comme vu n'a plus de position : il sert quand même à proposer le suivant.
  const seen = Object.values(rows).filter(row => row.category === "watched_items" && !row.deleted && row.payload?.id && row.payload.season != null && row.payload.episode != null)
    .map(({ payload }) => ({ contentType: "series", parentMetaId: payload.id, title: payload.name || "", seasonNumber: payload.season, episodeNumber: payload.episode, lastUpdatedEpochMs: payload.markedAtEpochMs || 0, isCompleted: true }));
  const newer = (a, b) => a.lastUpdatedEpochMs - b.lastUpdatedEpochMs || a.seasonNumber - b.seasonNumber || a.episodeNumber - b.episodeNumber;
  for (const entry of [...entries(rows), ...seen]) {
    if (!/^(tt\d+|tmdb:\d+)$/.test(entry.parentMetaId)) continue;
    const old = newest.get(entry.parentMetaId);
    if (!old || newer(entry, old) > 0) newest.set(entry.parentMetaId, entry);
  }
  // Un épisode fini est rendu avec next : la page cherche alors l'épisode suivant.
  return [...newest.values()].map(entry => ({ ...entry, next: isDone(entry) }))
    .filter(entry => entry.next ? entry.seasonNumber != null && entry.episodeNumber != null && !dismissed.includes(nextKey(entry)) : entry.lastPositionMs >= 1000)
    .sort((a, b) => b.lastUpdatedEpochMs - a.lastUpdatedEpochMs).slice(0, limit);
}

/** Lignes à envoyer pour une position, ou une liste vide si elle ne mérite pas d'être gardée. */
export function historyRows(rows, item, episode, positionMs, durationMs, ended, now = Date.now()) {
  if (!(durationMs >= PLACEHOLDER) || positionMs < 1000) return [];
  const previous = findProgress(rows, item, episode);
  const id = previous?.parentMetaId || item.imdbId || `tmdb:${item.tmdbId}`;
  const season = episode ? Number(episode.season) : null, number = episode ? Number(episode.number) : null;
  const name = item.name.slice(0, 500), completed = Boolean(ended) || positionMs / durationMs >= DONE;
  const at = episode ? { seasonNumber: season, episodeNumber: number } : {};
  const result = [{ category: "watch_progress", itemKey: progressKey(id, season, number), payload: {
    contentType: item.type, parentMetaId: id, parentMetaType: item.type,
    videoId: previous?.videoId || (episode ? `${id}:${season}:${number}` : id), title: name,
    lastPositionMs: Math.round(positionMs), durationMs: Math.round(durationMs), lastUpdatedEpochMs: now, isCompleted: completed, ...at,
  } }];
  if (completed && !isWatched(rows, item, episode)) result.push({ category: "watched_items", itemKey: `${item.type}:${id}:${season ?? -1}:${number ?? -1}`, payload: {
    id, type: item.type, name, markedAtEpochMs: now, ...(episode ? { season, episode: number } : {}),
  } });
  return result;
}

/** Retire toutes les positions d'un titre, comme « Retirer » dans l'application. */
export const forgetRows = (rows, id) => Object.values(rows).filter(row => row.category === "watch_progress" && !row.deleted && row.payload?.parentMetaId === id)
  .map(({ category, itemKey }) => ({ category, itemKey, payload: { removed: true }, deleted: true }));

/** Lignes qui marquent des épisodes (ou un film : [null]) comme vus ou non vus. Comme dans l'application, la reprise en cours est effacée. */
export function markRows(rows, item, episodes, on, now = Date.now()) {
  const ids = titleIds(item), types = item.type === "movie" ? ["movie", "film"] : ["series", "show", "tv", "tvshow", "anime"], result = [];
  const gone = (category, itemKey) => { const row = rows[`${category}|${itemKey}`]; if (row && !row.deleted) result.push({ category, itemKey, payload: { removed: true }, deleted: true }); };
  for (const episode of episodes) {
    const season = episode ? Number(episode.season) : null, number = episode ? Number(episode.number) : null, at = `${season ?? -1}:${number ?? -1}`;
    const seen = ids.some(id => types.some(type => { const row = rows[`watched_items|${type}:${id}:${at}`]; return row && !row.deleted; }));
    if (on && !seen) {
      const id = findProgress(rows, item, episode)?.parentMetaId || item.imdbId || `tmdb:${item.tmdbId}`;
      result.push({ category: "watched_items", itemKey: `${item.type}:${id}:${at}`, payload: { id, type: item.type, name: item.name.slice(0, 500), markedAtEpochMs: now, ...(episode ? { season, episode: number } : {}) } });
    }
    if (!on) for (const id of ids) for (const type of types) gone("watched_items", `${type}:${id}:${at}`);
    for (const [key, row] of Object.entries(rows)) if (row.category === "watch_progress" && !row.deleted && ids.includes(row.payload?.parentMetaId) && sameEpisode(row.payload, episode)) gone("watch_progress", key.slice("watch_progress|".length));
  }
  if (!on && item.type !== "movie") for (const id of ids) for (const type of types) gone("watched_items", `${type}:${id}:-1:-1`); // la série n'est plus entièrement vue
  return result;
}

/**
 * Suit une vidéo en envoyant peu : à la pause (au plus une fois par minute), toutes les dix minutes, et en quittant.
 * Rend la fonction à appeler quand le lecteur se ferme.
 */
export function follow(video, account, session, item, episode) {
  let sentAt = Date.now(), sentPosition = -1, ended = false, position = 0, duration = 0;
  const send = (closing = false) => {
    if (Math.abs(position - sentPosition) < 5000 && !ended) return;
    const rows = historyRows(session.state.rows, item, episode, position, duration, ended);
    if (!rows.length) return;
    sentAt = Date.now(); sentPosition = position;
    account.saveHistory(session, rows, closing).catch(() => { sentPosition = -1; });
  };
  const tick = () => {
    // Gardé à part : l'élément vidéo perd sa position quand le lecteur se ferme.
    if (Number.isFinite(video.duration) && video.currentTime > 0) { position = video.currentTime * 1000; duration = video.duration * 1000; }
    if (Date.now() - sentAt > 600000) send();
  };
  const pause = () => { tick(); if (!video.ended && Date.now() - sentAt > 60000) send(); };
  const finish = () => { tick(); ended = true; send(); ended = false; };
  const leave = () => send(true);
  video.addEventListener("timeupdate", tick); video.addEventListener("pause", pause); video.addEventListener("ended", finish);
  addEventListener("pagehide", leave);
  return () => { video.removeEventListener("timeupdate", tick); video.removeEventListener("pause", pause); video.removeEventListener("ended", finish); removeEventListener("pagehide", leave); send(); };
}
