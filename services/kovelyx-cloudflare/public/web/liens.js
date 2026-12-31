// Recherche des liens d'un titre, partagée par la fiche et le menu « Sources » du lecteur.
import { compatibility, streamName, streams } from "./core.js";
import { adaptive } from "./player.js";
import { prefs } from "./prefs.js";
import { audioRank, wanted } from "./subtitles.js";

export const videoId = (item, episode) => episode ? `${item.imdbId}:${Number(episode.season)}:${Number(episode.number)}` : item.imdbId;
export function streamFit(stream) {
  // Une page web ne peut pas envoyer les en-têtes que ces liens exigent.
  if (stream.behaviorHints?.proxyHeaders?.request) return { level: 2, label: "Illisible ici : réservé à l'application" };
  if (stream.url && adaptive(stream.url)) return { level: 1, label: "À essayer" };
  return compatibility(`${streamName(stream)}\n${stream.name || ""} ${stream.title || stream.description || ""}`);
}
export function sizeLabel(stream) {
  const bytes = Number(stream.behaviorHints?.videoSize);
  if (!(bytes > 0)) return "";
  const power = Math.min(4, Math.floor(Math.log(bytes) / Math.log(1024))), value = bytes / 1024 ** power;
  return `TAILLE ${value.toFixed(value < 10 && power > 1 ? 1 : 0).replace(".", ",")} ${["o", "Ko", "Mo", "Go", "To"][power]}`;
}

export class StreamSearch {
  /** find a la même forme que streams() ; remplaçable dans les tests. */
  constructor(session, item, episode, find = streams) {
    this.found = []; this.groups = []; this.errors = []; this.loading = true; this.listeners = new Set(); this.count = 0;
    const languages = prefs.audioFirst ? wanted(prefs.audio1, prefs.audio2, undefined, item.language) : [];
    this.done = find(session, item.type, videoId(item, episode), result => {
      const group = this.groups.find(entry => entry.id === result.id);
      if (group) { group.isLoading = false; group.hasError = Boolean(result.error); }
      if (result.error) this.errors.push(result);
      for (const stream of result.streams || []) this.found.push({ stream, addon: result.addon, addonId: result.id, logo: result.logo, index: this.count++, fit: streamFit(stream),
        language: languages.length ? audioRank(`${streamName(stream)} ${stream.name || ""} ${stream.title || stream.description || ""}`, languages) : 0 });
      this.found.sort((a, b) => a.fit.level - b.fit.level || a.language - b.language || a.index - b.index);
      this.changed();
    }, addons => { this.groups = addons.map(addon => ({ ...addon, isLoading: true })); this.changed(); }).finally(() => { this.loading = false; this.changed(); });
    this.done.catch(() => {});
  }
  changed() { for (const listener of this.listeners) listener(this); }
  /** Appelle listener tout de suite puis à chaque nouveauté ; rend la fonction qui arrête l'écoute. */
  watch(listener) { this.listeners.add(listener); listener(this); return () => this.listeners.delete(listener); }
  /** Attend une valeur de test(), ou null quand toutes les extensions ont répondu. */
  until(test) {
    return new Promise(resolve => {
      const check = () => {
        const value = test(this);
        if (!value && this.loading) return;
        this.listeners.delete(check); resolve(value || null);
      };
      this.listeners.add(check); check();
    });
  }
  get visible() { return prefs.hideUnreadable && prefs.player === "interne" ? this.found.filter(entry => entry.fit.level < 2) : this.found; }
  usable(debrid) { return this.found.filter(entry => entry.fit.level < 2 && (entry.stream.url || debrid)); }
  /** Lien de la même extension et du même groupe que celui déjà regardé : même équipe, même qualité. */
  sameGroup(media, debrid) {
    const group = media?.stream.behaviorHints?.bingeGroup;
    return prefs.bingeGroup && group ? this.usable(debrid).find(entry => entry.addonId === media.addonId && entry.stream.behaviorHints?.bingeGroup === group) : null;
  }
}
