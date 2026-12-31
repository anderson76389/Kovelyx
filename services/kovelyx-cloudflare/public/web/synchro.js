// Réglages partagés avec les applications : mêmes lignes et mêmes valeurs que CloudflareVisualSettingsSync et PortablePreferences.
import { DEFAULTS, onShared, prefs, shareable } from "./prefs.js";
import { languageCode } from "./subtitles.js";

const PENDING = "kovelyx.web.attente", PLAYER = "player_choices_v1";
const object = text => { try { const value = JSON.parse(text || "{}"); return value && typeof value === "object" && !Array.isArray(value) ? value : {}; } catch { return {}; } };
// Trois rangements dans le compte : valeur simple, valeur avec son type, ou texte JSON dans « value ».
const plain = (feature, key) => ({ feature, get: row => row[key], put: (row, value) => ({ ...row, [key]: value }) });
const typed = (feature, key, type) => ({ feature, get: row => row[key]?.value, put: (row, value) => ({ ...row, [key]: { type, value } }) });
const nested = (feature, key, more = () => ({})) => ({ feature, get: row => object(row.value)[key], put: (row, value) => ({ ...row, value: JSON.stringify({ ...object(row.value), [key]: value, ...more(value) }) }) });
const named = { device: "appareil", none: "aucun" }, back = { appareil: "device", aucun: "none" }, KEPT = ["default", "original", "forced"];
const language = (key, optional) => {
  const field = plain(PLAYER, key);
  return { ...field, get: row => { const value = field.get(row); return value === undefined ? undefined : named[value] || (KEPT.includes(value) ? value : languageCode(value) || (optional ? "" : undefined)); },
    put: (row, value) => field.put(row, back[value] || value) };
};
export const FIELDS = {
  audio1: language("preferred_audio_language"), audio2: language("secondary_preferred_audio_language", true),
  sub1: language("subtitle_preferred_language"), sub2: language("subtitle_secondary_language", true),
  subPreferredOnly: plain(PLAYER, "subtitle_show_only_preferred_languages"), subForced: plain(PLAYER, "subtitle_use_forced_subtitles"),
  subSdh: plain(PLAYER, "subtitle_strip_sdh"), subBold: plain(PLAYER, "subtitle_bold"), subOutline: plain(PLAYER, "subtitle_outline_enabled"),
  nextEpisode: plain(PLAYER, "stream_auto_play_next_episode_enabled"), bingeGroup: plain(PLAYER, "stream_auto_play_reuse_binge_group"),
  skipIntro: plain(PLAYER, "skip_intro_enabled"),
  theme: typed("visual_theme_v1", "selected_theme", "string"), themeColors: typed("visual_theme_v1", "custom_theme_colors", "string"), amoled: typed("visual_theme_v1", "amoled_enabled", "boolean"),
  sizeBadges: typed("visual_stream_badges_v1", "show_file_size_badges", "boolean"),
  continueWatching: nested("visual_continue_watching_v1", "isVisible"), blurNext: nested("visual_continue_watching_v1", "blur_continue_watching_next_up"),
  // Épisodes suivants retirés à la main : on ajoute aux retraits des autres appareils, on n'en efface jamais.
  dismissed: { feature: "visual_continue_watching_v1", get: row => object(row.value).dismissedNextUpKeys, put: (row, value) => { const all = object(row.value); return { ...row, value: JSON.stringify({ ...all, dismissedNextUpKeys: [...new Set([...(all.dismissedNextUpKeys || []), ...value])] }) }; } },
  blurUnwatched: nested("visual_meta_v1", "blur_unwatched_episodes"),
  posterWidth: nested("visual_posters_v1", "widthDp", value => ({ heightDp: Math.floor(value * 3 / 2) })),
};

export const clearPending = () => localStorage.removeItem(PENDING);
const waiting = () => object(localStorage.getItem(PENDING));
function keep(profileId, name, value) {
  const all = waiting(), mine = { ...all[profileId] };
  if (value === undefined) delete mine[name]; else mine[name] = value;
  if (Object.keys(mine).length) all[profileId] = mine; else delete all[profileId];
  if (Object.keys(all).length) localStorage.setItem(PENDING, JSON.stringify(all)); else clearPending();
}

/** Valeurs du profil ; une valeur absente ou d'un autre type garde celle de départ. */
export function readShared(rows) {
  const result = {};
  for (const [name, field] of Object.entries(FIELDS)) {
    const row = rows[`profile_settings|${field.feature}`], value = row && !row.deleted ? field.get(row.payload) : undefined;
    result[name] = typeof value === typeof DEFAULTS[name] && Array.isArray(value) === Array.isArray(DEFAULTS[name]) ? value : DEFAULTS[name];
  }
  return result;
}

/** Relie les réglages au profil ouvert. report(erreur ou null) est appelé après chaque envoi. */
export class SharedSettings {
  constructor(account, session) {
    this.account = account; this.session = session; this.report = null; this.queue = Promise.resolve();
    onShared((name, value) => { keep(session.profile.id, name, value); void this.flush(); });
  }
  close() { onShared(null); }
  /** Prend les valeurs du compte, sauf celles changées ici et pas encore envoyées. */
  receive() { Object.assign(prefs, readShared(this.session.state.rows), shareable(waiting()[this.session.profile.id] || {})); }
  flush() {
    this.queue = this.queue.then(() => this.send()).then(sent => { if (sent) this.report?.(null); }, error => { this.report?.(error); });
    return this.queue;
  }
  async send() {
    const { session, account } = this, id = session.profile.id, features = new Set(Object.keys(shareable(waiting()[id] || {})).map(name => FIELDS[name].feature));
    let sent = 0;
    for (const feature of features) {
      for (let tries = 0; ; tries++) {
        const row = session.state.rows[`profile_settings|${feature}`], present = row && !row.deleted;
        const changes = Object.entries(shareable(waiting()[id] || {})).filter(([name]) => FIELDS[name].feature === feature);
        // Une application jamais synchronisée remplacerait tous ses réglages d'apparence par cette seule valeur : on attend sa première synchronisation.
        if (!present && feature !== PLAYER) break;
        const payload = changes.reduce((value, [name, wanted]) => FIELDS[name].put(value, wanted), present ? row.payload : {});
        try {
          if (JSON.stringify(payload) !== JSON.stringify(present ? row.payload : null)) await account.saveSetting(session, feature, payload);
          const now = waiting()[id] || {};
          for (const [name, value] of changes) if (now[name] === value) keep(id, name);
          sent++; break;
        } catch (error) {
          if (error.status !== 409 || tries === 2) throw error;
          await account.refresh(session, true); // changé ailleurs entre-temps : seule la valeur choisie ici est reposée par-dessus
        }
      }
    }
    return sent;
  }
}
