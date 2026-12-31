// Menu des sous-titres du lecteur : ceux de la vidéo, ceux des extensions, ou un fichier.
import { addonSubtitles } from "./core.js";
import { videoId } from "./liens.js";
import { embeddedTracks } from "./player.js";
import { DEFAULTS, OUTLINE_COLORS, TEXT_COLORS, prefs, setPref, subtitleStyle } from "./prefs.js";
import { SubtitleTrack, applySubtitleStyle, decode, languageCode, languageName, loadSubtitles, parseSubtitles, rank, wanted } from "./subtitles.js";

const OFF = "__off__", UNKNOWN = "__unknown__";
const clock = value => `${Math.floor(value / 60)}:${String(Math.floor(value) % 60).padStart(2, "0")}`;

/** push(état) met à jour la page du lecteur ; engine() rend le lecteur Shaka en cours, ou null. */
export function subtitleMenu({ video, layer, session, push, warn, engine }) {
  const own = new SubtitleTrack(video, layer);
  let offers = [], current = null, touched = false, loading = false, attempt = 0, visit = 0, media = null, languages = [], captured = -1, near = [];
  const embedded = () => embeddedTracks(video, engine(), own.track).text;
  const nameOf = track => `${track.language}|${track.label}`;
  const languageOf = entry => entry.lang || entry.language || entry.label || "";
  const keyOf = value => languageCode(value) || UNKNOWN;
  const redraw = () => own.draw(subtitleStyle());
  redraw();

  function options() {
    const only = prefs.subPreferredOnly && languages.length, inside = embedded();
    return [
      ...inside.map((track, index) => ({ id: `video:${index}`, kind: "builtIn", index, languageKey: keyOf(track.language), sourceLabel: "Intégré",
        title: track.label || languageName(track.language), metadata: track.forced ? "Forcé" : "", isSelected: current === nameOf(track), track })),
      ...offers.map((offer, index) => ({ id: `extension:${index}`, kind: "addon", index, languageKey: keyOf(languageOf(offer.entry)), sourceLabel: offer.from,
        title: offer.title || languageName(languageOf(offer.entry)), metadata: "", isSelected: current === offer, offer }))
        .filter(option => !only || option.isSelected || option.offer.cues || rank(languageOf(option.offer.entry), languages) < languages.length),
    ];
  }
  function refresh() {
    const list = options(), selected = list.find(option => option.isSelected), keys = [...new Set(list.map(option => option.languageKey))];
    const label = key => key === UNKNOWN ? "Langue inconnue" : languageName(key);
    keys.sort((a, b) => rank(a, languages) - rank(b, languages) || label(a).localeCompare(label(b), "fr"));
    const color = subtitleStyle();
    push({
      subtitleLanguageItems: [{ key: OFF, label: "Aucun", count: 0, isSelected: !selected },
        ...keys.map(key => ({ key, label: label(key), count: list.filter(option => option.languageKey === key).length, isSelected: selected?.languageKey === key }))],
      subtitleOptionItems: list.map(({ track, offer, ...option }) => option),
      selectedSubtitleLanguageKey: selected?.languageKey || OFF, selectedSubtitleOptionId: selected?.id || "",
      isLoadingAddonSubtitles: loading, hasSelectedAddonSubtitle: selected?.kind === "addon", subtitleDelayMs: Math.round(own.delay * 1000),
      customSubtitleStylingEnabled: prefs.subCustom, subtitleColorSwatches: TEXT_COLORS, subtitleOutlineColorSwatches: OUTLINE_COLORS,
      subtitleStyle: { textColor: color.text, outlineColor: color.outlineColor, outlineEnabled: color.outline, bold: color.bold, fontSizeSp: color.font, bottomOffset: color.bottom },
      subtitleAutoSyncCapturedPositionMs: captured, subtitleAutoSyncCues: near.map((cue, index) => ({ index, timeLabel: clock(cue.start), text: cue.text })),
    });
  }
  const tracks = () => embedded().map((track, index) => ({ id: index, index, label: track.label, language: track.language, selected: current === nameOf(track) }));
  const off = () => { attempt++; for (const track of embedded()) if (track.active) track.select(false); own.set([]); current = null; captured = -1; near = []; };
  const pickEmbedded = track => { off(); track.select(true); current = nameOf(track); refresh(); };
  async function pickOffer(offer) {
    off(); const mine = attempt; current = offer; refresh();
    try {
      const cues = offer.cues || await loadSubtitles(offer.entry.url);
      if (mine !== attempt) return;
      if (!cues.length) throw new Error("Ce sous-titre est vide ou dans un format inconnu.");
      own.set(cues); refresh();
    } catch (error) { if (mine === attempt) { current = null; refresh(); warn(error.message); } }
  }
  /** Choix automatique : sous-titres forcés ou de la langue voulue, tant que la personne n'a rien choisi. */
  function choose() {
    const forced = prefs.sub1 === "forced", asked = forced ? wanted(prefs.audio1, prefs.audio2, undefined, media?.item.language) : languages;
    if (touched || current || !asked.length) return;
    const best = rows => rows.filter(row => row.at < asked.length).sort((a, b) => a.at - b.at)[0];
    const inside = embedded().map(track => ({ track, at: rank(track.language, asked) }));
    const track = ((forced || prefs.subForced) && best(inside.filter(row => row.track.forced))) || (!forced && best(inside.filter(row => !row.track.forced)));
    const offer = !forced && best(offers.map(entry => ({ entry, at: rank(languageOf(entry.entry), asked) })));
    if (track && (!offer || track.at <= offer.at)) pickEmbedded(track.track);
    else if (offer && !loading) void pickOffer(offer.entry);
  }
  function search() {
    const mine = visit, playable = rows => rows.filter(row => /^https?:/.test(row.url || ""));
    offers = playable(media?.stream.subtitles || []).map(entry => ({ entry, from: "Lien" }));
    loading = Boolean(media?.item.imdbId); refresh();
    if (!loading) return;
    addonSubtitles(session, media.item.type, videoId(media.item, media.episode), (from, rows) => {
      if (mine === visit) { offers = offers.concat(playable(rows).map(entry => ({ entry, from }))); refresh(); }
    }).catch(() => {}).finally(() => { if (mine === visit) { loading = false; refresh(); choose(); } });
  }
  const style = (name, value) => { setPref(name, value); applySubtitleStyle(subtitleStyle()); refresh(); };
  const step = (name, value, least, most) => style(name, Math.max(least, Math.min(most, Number(prefs[name]) + value)));
  const delay = seconds => { own.delay = Math.max(-60, Math.min(60, Math.round(seconds * 1000) / 1000)); own.draw(); refresh(); };

  const commands = {
    selectBuiltInSubtitleTrack(index) { touched = true; const track = embedded()[index]; if (track) pickEmbedded(track); else { off(); refresh(); } },
    selectAddonSubtitle(index) { touched = true; if (offers[index]) void pickOffer(offers[index]); },
    fetchAddonSubtitles() { visit++; search(); },
    subtitleDelayDelta(ms) { delay(own.delay + ms / 1000); }, subtitleDelayReset() { delay(0); },
    // Les cinq répliques les plus proches du moment capturé ; choisir la bonne règle le délai, comme sur PC.
    subtitleAutoSyncCapture() {
      captured = Math.round(video.currentTime * 1000);
      near = [...own.source].sort((a, b) => Math.abs(a.start * 1000 - captured) - Math.abs(b.start * 1000 - captured)).slice(0, 5).sort((a, b) => a.start - b.start); refresh();
    },
    subtitleAutoSyncReload() { captured = -1; near = []; refresh(); },
    subtitleAutoSyncCue(index) { if (near[index]) delay((captured - 300) / 1000 - near[index].start); },
    subtitleCustomStyleToggle() { style("subCustom", !prefs.subCustom); },
    subtitleFontSizeDelta(value) { step("subFont", value, 6, 40); }, subtitleBottomOffsetDelta(value) { step("subBottom", value, 0, 200); },
    subtitleOutlineToggle() { style("subOutline", !prefs.subOutline); }, subtitleBoldToggle() { style("subBold", !prefs.subBold); },
    subtitleTextColor(index) { if (TEXT_COLORS[index]) style("subText", prefs.subText.slice(0, 3) + TEXT_COLORS[index].slice(3)); },
    subtitleOutlineColor(index) { if (OUTLINE_COLORS[index]) style("subOutlineColor", OUTLINE_COLORS[index]); },
    subtitleTextOpacity(value) { style("subText", `#${Math.round(Math.max(0, Math.min(100, value)) * 2.55).toString(16).padStart(2, "0").toUpperCase()}${prefs.subText.slice(3)}`); },
    subtitleStyleReset() { for (const name of ["subCustom", "subFont", "subBottom", "subText", "subBackground", "subOutline", "subOutlineColor", "subBold"]) setPref(name, DEFAULTS[name]); applySubtitleStyle(subtitleStyle()); refresh(); },
  };
  return {
    choose, refresh, tracks,
    command(type, value) { if (!Object.hasOwn(commands, type)) return false; commands[type](value); return true; },
    open(next) { visit++; off(); own.delay = 0; touched = false; media = next; languages = wanted(prefs.sub1, prefs.sub2); search(); },
    close() { visit++; off(); },
    native(on) { own.native = on; own.draw(); },
    async file(file) {
      const cues = parseSubtitles(decode(new Uint8Array(await file.arrayBuffer())));
      if (!cues.length) { warn("Ce fichier ne contient pas de sous-titres lisibles."); return; }
      const offer = { entry: {}, from: "Fichier", title: file.name, cues };
      touched = true; offers = [...offers, offer]; await pickOffer(offer);
    },
  };
}
