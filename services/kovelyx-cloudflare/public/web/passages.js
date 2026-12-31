// Intros, résumés et génériques. TheIntroDB accepte les pages web, sans clé ; IntroDB, prévu dans l'application, les refuse.
const SERVICE = "https://api.theintrodb.org/v2/media";
const LABELS = { intro: "Passer l’intro", recap: "Passer le récap", credits: "Passer l’outro" };
const seconds = value => Number.isFinite(value) ? value / 1000 : null;

export function readPassages(data) {
  return Object.keys(LABELS).flatMap(type => (Array.isArray(data?.[type]) ? data[type] : []).map(row => ({ type, label: LABELS[type], start: seconds(row?.start_ms) ?? 0, end: seconds(row?.end_ms) })))
    .filter(row => row.start >= 0 && (row.end === null ? row.type === "credits" && row.start > 0 : row.end > row.start));
}
/** Passages d'un titre, ou une liste vide : la lecture ne dépend jamais de ce service. */
export async function findPassages(item, episode) {
  if (!item?.tmdbId) return [];
  const query = new URLSearchParams({ tmdb_id: item.tmdbId, ...(episode && { season: Number(episode.season), episode: Number(episode.number) }) });
  try {
    const response = await fetch(`${SERVICE}?${query}`, { credentials: "omit", referrerPolicy: "no-referrer", signal: AbortSignal.timeout(10000) });
    return response.ok ? readPassages(await response.json()) : [];
  } catch { return []; }
}
/** Passage à proposer maintenant. Un générique qui va jusqu'à la fin n'a rien à passer : la carte de l'épisode suivant s'en charge. */
export const passageAt = (list, time, duration) => list.find(row => row.end !== null && time >= row.start && time < row.end - 1 && row.end < duration - (row.type === "credits" ? 5 : 1)) || null;
/** Début du générique final, s'il va presque jusqu'à la fin de la vidéo. */
export function creditsStart(list, duration) {
  const rows = list.filter(row => row.type === "credits" && row.start > duration / 2 && row.start < duration && (row.end === null || duration - row.end <= 30));
  return rows.length ? Math.min(...rows.map(row => row.start)) : null;
}
