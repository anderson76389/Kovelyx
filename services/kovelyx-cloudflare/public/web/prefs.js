// Réglages de Kovelyx Web, et couleurs des applications. Ceux de SHARED suivent le profil (synchro.js), les autres restent dans ce navigateur.
import { applySubtitleStyle } from "./subtitles.js";

const NAME = "kovelyx.web.reglages";
export const DEFAULTS = { player: "interne", engine: "auto", hideUnreadable: false, posterWidth: 126, theme: "WHITE", themeColors: "", amoled: false,
  audio1: "appareil", audio2: "", audioFirst: true, sub1: "aucun", sub2: "", subPreferredOnly: false, subForced: false, subSdh: false,
  subCustom: true, subFont: 18, subBottom: 20, subText: "#FFFFFFFF", subBackground: "transparent", subOutline: true, subOutlineColor: "#FF000000", subBold: false,
  speed: "1", fit: "contain", volume: 1, loadingOverlay: true, pauseOverlay: true, holdSpeed: true, holdValue: "2",
  autoPlay: false, nextEpisode: false, bingeGroup: true, nextThreshold: "99", continueWatching: true, blurUnwatched: false, dismissed: [], skipIntro: true, autoSkip: false, blurNext: false, sizeBadges: true, addonLogos: true };
export const SHARED = new Set(["audio1", "audio2", "sub1", "sub2", "subPreferredOnly", "subForced", "subSdh", "subBold", "subOutline", "nextEpisode", "bingeGroup", "skipIntro",
  "theme", "themeColors", "amoled", "sizeBadges", "continueWatching", "dismissed", "blurNext", "blurUnwatched", "posterWidth"]);
const only = (values, shared) => Object.fromEntries(Object.entries(values).filter(([name]) => name in DEFAULTS && SHARED.has(name) === shared));
export const shareable = values => only(values, true);
/** Réglages de la première version web, traduits dans les valeurs des applications. */
export function migrate(saved) {
  const { subSize, subColor, subOffset, ...rest } = saved;
  if (subSize && !rest.subFont) rest.subFont = Math.max(6, Math.min(40, Math.round(18 * Number(subSize) / 200) * 2));
  if (/^#[0-9a-f]{6}$/i.test(subColor || "") && !rest.subText) rest.subText = `#FF${subColor.slice(1).toUpperCase()}`;
  if (subOffset && rest.subBottom === undefined) rest.subBottom = { 1: 40, 3: 70 }[subOffset] || 20;
  return rest;
}
export const prefs = { ...DEFAULTS };
try { Object.assign(prefs, only(migrate(JSON.parse(localStorage.getItem(NAME) || "{}")), false)); } catch { /* réglages illisibles : valeurs de départ */ }
let share = null;
export function onShared(send) { share = send; }
export function setPref(name, value) {
  prefs[name] = value;
  if (SHARED.has(name)) share?.(name, value); else localStorage.setItem(NAME, JSON.stringify(only(prefs, false)));
}
/** Remet les réglages de ce navigateur à zéro, sans toucher à ceux du profil. */
export function resetPrefs() { localStorage.removeItem(NAME); Object.assign(prefs, only(DEFAULTS, false)); }
export function forgetShared() { Object.assign(prefs, only(DEFAULTS, true)); }

/** Style des sous-titres ; sans apparence personnalisée, celui de départ des applications. */
export function subtitleStyle() {
  const from = prefs.subCustom ? prefs : DEFAULTS;
  return { font: Number(prefs.subFont), bottom: Number(prefs.subBottom), text: from.subText, background: from.subBackground,
    outline: from.subOutline, outlineColor: from.subOutlineColor, bold: from.subBold, sdh: prefs.subSdh };
}

export const SPEEDS = Object.fromEntries([0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2].map(value => [String(value), value === 1 ? "1x (Normal)" : `${value}x`]));
export const FITS = { contain: "Ajuster", cover: "Zoom", fill: "Étirer" };
export const TEXT_COLORS = ["#FFFFFFFF", "#FFFFD700", "#FF00E5FF", "#FFFF5C5C", "#FF00FF88", "#FF9B59B6", "#FFF97316", "#FF22C55E", "#FF3B82F6", "#FF000000"];
export const OUTLINE_COLORS = ["#FF000000", "#FFFFFFFF", "#FF00E5FF", "#FFFF5C5C"];
export const BACKGROUNDS = { transparent: "Transparent", "rgba(0,0,0,.55)": "Noir", "rgba(17,24,39,.72)": "Gris", "rgba(127,29,29,.68)": "Rouge", "rgba(6,78,59,.68)": "Vert", "rgba(30,58,138,.68)": "Bleu" };

// Palettes reprises de ThemeColors.kt : nom, accent, accent foncé, texte sur accent, contour actif, fond, surface, carte, dégradé.
export const THEMES = {
  GOLD: ["Or", "#e8a91c", "#9a6200", "#111111", "#ffd45c", "#0f0e0b", "#1d1a14", "#262116", ["#8a5700", "#e8a91c", "#fff1a8", "#ffd45c", "#9a6200"]],
  JADE: ["Jade", "#22d37c", "#0bbf9a", "#111111", "#7bf08d", "#0b0f0d", "#141d18", "#16251d", ["#7bf08d", "#22d37c", "#0bbf9a"]],
  ROSE_GOLD: ["Or rose", "#ec70a9", "#b75aff", "#111111", "#ffb37a", "#100c0f", "#1f161d", "#281a24", ["#b75aff", "#ec70a9", "#ffb37a"]],
  ARCTIC_BLUE: ["Bleu arctique", "#3185f5", "#4d55e8", "#ffffff", "#4de3ff", "#0b0e14", "#141a24", "#161e2a", ["#4de3ff", "#3185f5", "#4d55e8"]],
  GRAPHITE: ["Graphite", "#aab2be", "#687381", "#111111", "#f3f5f7", "#0c0d0f", "#17191d", "#20242a", ["#f3f5f7", "#aab2be", "#687381"]],
  WHITE: ["Blanc", "#f5f5f5", "#e0e0e0", "#111111", "#ffffff", "#0d0d0d", "#1a1a1a", "#222222"],
  CRIMSON: ["Cramoisi", "#e53935", "#c62828", "#ffffff", "#ff5252", "#0d0d0d", "#1a1a1a", "#241a1a"],
  OCEAN: ["Océan", "#1e88e5", "#1565c0", "#ffffff", "#42a5f5", "#0d0d0f", "#1a1a1e", "#1a1f24"],
  VIOLET: ["Violet", "#8e24aa", "#6a1b9a", "#ffffff", "#ab47bc", "#0d0d0f", "#1a1a1e", "#1f1a24"],
  EMERALD: ["Émeraude", "#43a047", "#2e7d32", "#ffffff", "#66bb6a", "#0d0d0d", "#1a1a1a", "#1a241a"],
  AMBER: ["Ambre", "#fb8c00", "#ef6c00", "#ffffff", "#ffa726", "#0f0d0d", "#1e1a1a", "#24201a"],
  ROSE: ["Rose", "#d81b60", "#c2185b", "#ffffff", "#ec407a", "#0d0d0d", "#1a1a1a", "#241a1f"],
};
const bytes = hex => [1, 3, 5].map(at => parseInt(hex.slice(at, at + 2), 16));
const blend = (base, tint, share) => `#${bytes(base).map((value, at) => Math.round(value + (bytes(tint)[at] - value) * share).toString(16).padStart(2, "0")).join("")}`;
const light = hex => bytes(hex).map(value => value / 255).map(value => value <= .04045 ? value / 12.92 : ((value + .055) / 1.055) ** 2.4).reduce((sum, value, at) => sum + value * [.2126, .7152, .0722][at], 0);
/** Couleurs personnalisées du profil : mêmes calculs que CustomThemePalette. */
function customTheme(text) {
  const colors = String(text || "").split(",").map(color => color.trim().replace(/^#?/, "#"));
  const [first, accent, third] = colors.length === 3 && colors.every(color => /^#[0-9a-f]{6}$/i.test(color)) ? colors : ["#b75aff", "#ec70a9", "#ffb37a"], all = [first, accent, third];
  return ["Personnalisé", accent, third, light(accent) > .179 ? "#000000" : "#ffffff", all.reduce((best, color) => light(color) > light(best) ? color : best),
    blend("#0c0d0f", accent, .025), blend("#17191d", accent, .045), blend("#20242a", accent, .06), all];
}
/** Palette en cours. Les applications partent de Blanc quand rien n'est choisi. */
export function palette({ name: id, amoled = false, colors } = { name: prefs.theme, amoled: prefs.amoled, colors: prefs.themeColors }) {
  const [name, accent, strong, onAccent, focus, background, elevated, card, gradient = [accent, accent]] = id === "CUSTOM" ? customTheme(colors) : THEMES[id] || THEMES.WHITE;
  return { name, accent, strong, onAccent, focus, background: amoled ? "#000000" : background, elevated, card, gradient, amoled };
}
export function applyAppearance() {
  const colors = palette(), style = document.documentElement.style;
  for (const [name, value] of Object.entries({ "--lav": colors.accent, "--sur": colors.onAccent, "--focus": colors.focus, "--bg": colors.background, "--panel": colors.elevated, "--panel2": colors.card })) style.setProperty(name, value);
  style.setProperty("--affiche", `${Math.round(Math.max(80, Math.min(220, prefs.posterWidth)) * 1.2)}px`);
  applySubtitleStyle(subtitleStyle());
}
