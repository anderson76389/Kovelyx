// Compte Trakt de la personne : connexion par code, suivi de la lecture et titres vus. Les jetons restent dans ce navigateur.
import { ApiError } from "./core.js";

const SERVER = "https://api.trakt.tv", REDIRECT = "kovelyx://auth/trakt";
const ids = item => ({ ...(item.imdbId && { imdb: item.imdbId }), ...(item.tmdbId && { tmdb: Number(item.tmdbId) }) });
export function scrobbleBody(item, episode, progress) {
  const value = Math.round(Math.max(0, Math.min(100, progress)) * 100) / 100;
  return item.type === "movie" ? { movie: { ids: ids(item) }, progress: value } : { show: { ids: ids(item) }, episode: { season: Number(episode.season), number: Number(episode.number) }, progress: value };
}
export function historyBody(item, episodes) {
  if (item.type === "movie") return { movies: [{ ids: ids(item) }] };
  const seasons = new Map();
  for (const { season, number } of episodes) seasons.set(Number(season), [...(seasons.get(Number(season)) || []), { number: Number(number) }]);
  return { shows: [{ ids: ids(item), seasons: [...seasons].map(([number, list]) => ({ number, episodes: list })) }] };
}

export class Trakt {
  /** load() et save(valeur ou null) gardent { clientId, secret, access, refresh, until } dans le navigateur. */
  constructor(load, save) { this.load = load; this.save = save; }
  get connected() { return Boolean(this.load()?.access); }
  async send(path, { body, headers = {}, keepalive = false } = {}) {
    try {
      return await fetch(SERVER + path, { method: body ? "POST" : "GET", credentials: "omit", cache: "no-store", keepalive, body: body && JSON.stringify(body),
        headers: { accept: "application/json", ...(body && { "content-type": "application/json" }), "trakt-api-version": "2", ...headers }, signal: AbortSignal.timeout(20000) });
    } catch { throw new ApiError("Trakt ne répond pas. Réessayez dans un instant."); }
  }
  keep(clientId, secret, token) { this.save({ clientId, secret, access: token.access_token, refresh: token.refresh_token, until: Date.now() + (token.expires_in || 86400) * 1000 }); }
  /** Demande un code. Rend { code, url, wait } ; wait() se termine quand la personne a validé, et rend faux si on abandonne. */
  async begin(clientId, secret, alive) {
    const response = await this.send("/oauth/device/code", { body: { client_id: clientId } });
    if (!response.ok) throw new ApiError("Trakt ne reconnaît pas cet identifiant client.");
    const device = await response.json(), limit = Date.now() + device.expires_in * 1000;
    let pause = Math.max(1, device.interval || 5) * 1000;
    return { code: device.user_code, url: /^https:\/\/([a-z]+\.)?trakt\.tv\//.test(device.verification_url) ? device.verification_url : "https://trakt.tv/activate", wait: async () => {
      while (Date.now() < limit) {
        await new Promise(resolve => setTimeout(resolve, pause));
        if (!alive()) return false;
        let answer;
        try { answer = await this.send("/oauth/device/token", { body: { code: device.device_code, client_id: clientId, client_secret: secret } }); } catch { continue; }
        if (!alive()) return false;
        if (answer.ok) { this.keep(clientId, secret, await answer.json()); return true; }
        if (answer.status === 429) pause += 1000;
        else if (answer.status === 418) throw new ApiError("La connexion a été refusée sur Trakt.");
        else if (answer.status === 401 || answer.status === 403) throw new ApiError("Trakt ne reconnaît pas ce secret client.");
        else if (answer.status !== 400 && answer.status < 500) break;
      }
      throw new ApiError("Le code n'est plus valable. Recommencez.");
    } };
  }
  /** En-têtes de la personne, avec un jeton encore valable. */
  async headers() {
    const kept = this.load();
    if (!kept?.access) return null;
    if (kept.until - Date.now() < 3600000) await (this.renewing ??= this.renew(kept).finally(() => { this.renewing = null; }));
    const now = this.load();
    return now?.access ? { authorization: `Bearer ${now.access}`, "trakt-api-key": now.clientId } : null;
  }
  async renew({ clientId, secret, refresh }) {
    const response = await this.send("/oauth/token", { body: { refresh_token: refresh, client_id: clientId, client_secret: secret, redirect_uri: REDIRECT, grant_type: "refresh_token" } });
    if (response.ok) this.keep(clientId, secret, await response.json());
    else if ([400, 401, 403].includes(response.status)) { this.save(null); throw new ApiError("La connexion à Trakt a expiré. Reconnectez-vous dans Paramètres, Suivi."); }
  }
  async post(path, body, keepalive) {
    const headers = await this.headers();
    if (!headers) return;
    const response = await this.send(path, { body, headers, keepalive });
    if (response.status === 401) { this.save(null); throw new ApiError("La connexion à Trakt a expiré. Reconnectez-vous dans Paramètres, Suivi."); }
    if (!response.ok && response.status !== 409) throw new ApiError("Trakt n'a pas enregistré ce changement."); // 409 : déjà noté
  }
  mark(item, episodes, on) { return this.post(on ? "/sync/history" : "/sync/history/remove", historyBody(item, episodes)); }
  async disconnect() {
    const kept = this.load(); this.save(null);
    if (kept?.access) await this.send("/oauth/revoke", { body: { token: kept.access, client_id: kept.clientId, client_secret: kept.secret } }).catch(() => {});
  }
  /** Suit une vidéo comme l'application : début, pause, arrêt. Trakt marque « vu » à partir de 80 %. */
  follow(video, item, episode) {
    if (!this.connected || !item || (item.type !== "movie" && !episode)) return () => {};
    let state = "", progress = 0;
    const say = (action, keepalive) => { if (state === action || (!state && action !== "start")) return; state = action; void this.post(`/scrobble/${action}`, scrobbleBody(item, episode, progress), keepalive).catch(() => {}); };
    const real = () => video.duration >= 121; // une vidéo d'attente du débrideur n'est jamais notée
    const tick = () => { if (video.duration > 0 && video.currentTime > 0) progress = video.currentTime / video.duration * 100; };
    const play = () => { tick(); if (real()) say("start"); }, pause = () => { tick(); if (!video.ended) say("pause"); }, end = () => { progress = 100; say("stop"); }, leave = () => say("stop", true);
    const all = { timeupdate: tick, playing: play, pause, ended: end };
    for (const [name, run] of Object.entries(all)) video.addEventListener(name, run);
    addEventListener("pagehide", leave);
    return () => { for (const [name, run] of Object.entries(all)) video.removeEventListener(name, run); removeEventListener("pagehide", leave); say("stop"); };
  }
}
