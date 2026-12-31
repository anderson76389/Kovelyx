// Sous-titres et langues de Kovelyx Web.
const ISO3 = { fre: "fr", fra: "fr", eng: "en", spa: "es", ger: "de", deu: "de", ita: "it", por: "pt", pob: "pt-br", pb: "pt-br", dut: "nl", nld: "nl", ara: "ar", rus: "ru", jpn: "ja", chi: "zh", zho: "zh", kor: "ko", tur: "tr", pol: "pl", rum: "ro", ron: "ro", swe: "sv", dan: "da", nor: "no", nob: "no", fin: "fi", gre: "el", ell: "el", heb: "he", cze: "cs", ces: "cs", hun: "hu", vie: "vi", tha: "th", ukr: "uk", bul: "bg", hrv: "hr", srp: "sr", slo: "sk", slk: "sk", slv: "sl", ind: "id", may: "ms", msa: "ms", per: "fa", fas: "fa", hin: "hi", cat: "ca" };
const NAMES = { french: "fr", francais: "fr", "français": "fr", english: "en", anglais: "en", spanish: "es", espagnol: "es", german: "de", allemand: "de", italian: "it", italien: "it" };
export function languageCode(value) {
  const text = String(value || "").trim().toLowerCase().replace(/_/g, "-"), base = text.split("-")[0];
  if (!text || ["und", "unknown", "mul", "zxx"].includes(base)) return "";
  const code = ISO3[base] || NAMES[text] || (/^[a-z]{2}$/.test(base) ? base : "");
  return code === "pt" && /-br$/.test(text) ? "pt-br" : code;
}
export function languageName(value) {
  const code = languageCode(value);
  if (!code) return String(value || "").trim() && !/^und$/i.test(value) ? String(value) : "Langue inconnue";
  const name = new Intl.DisplayNames("fr", { type: "language" }).of(code);
  return name[0].toUpperCase() + name.slice(1);
}
export const LANGUAGE_CODES = ["fr", "en", "es", "de", "it", "pt", "pt-br", "nl", "ar", "ja", "ko", "zh", "ru", "tr", "pl", "ro", "sv", "da", "no", "fi", "el", "he", "cs", "hu", "uk", "vi", "th", "id", "hi"];
const same = (a, b) => a === b || a.split("-")[0] === b.split("-")[0];
/** Langues voulues, dans l'ordre. « appareil » suit le navigateur, « original » le titre ; « aucun », « default » et « forced » rendent une liste vide. */
export function wanted(first, second, device = navigator.language, original = "") {
  if (["aucun", "default", "forced"].includes(first)) return [];
  return [first, second].map(value => value === "appareil" ? languageCode(device) : value === "original" ? languageCode(original) : value).filter(Boolean);
}
export function rank(value, languages) {
  const code = languageCode(value);
  const at = code ? languages.findIndex(language => same(language, code)) : -1;
  return at < 0 ? languages.length : at;
}

/** Langues audio annoncées par le nom d'un lien : 0 = dans la bonne langue, 1 = plusieurs langues, 2 = inconnue ou autre. */
export function audioRank(name, languages) {
  const text = ` ${String(name || "").replace(/[._[\](){}|/+-]/g, " ")} `;
  const patterns = { fr: /\b(vff|vfq|vfi|vf2?|truefrench|french|fran[cç]ais)\b|🇫🇷/i, en: /\b(english|eng|anglais)\b|🇬🇧|🇺🇸/i, es: /\b(spanish|castellano|espa[nñ]ol|latino)\b|🇪🇸|🇲🇽/i, de: /\b(german|deutsch)\b|🇩🇪/i, it: /\b(italian|ita)\b|🇮🇹/i, pt: /\b(portuguese|dublado)\b|🇵🇹|🇧🇷/i, ja: /\b(japanese|jpn)\b|🇯🇵/i };
  const subtitled = /\b(vostfr|subfrench)\b/i.test(text);
  if (languages.some(language => patterns[language.split("-")[0]]?.test(subtitled ? text.replace(/fran[cç]ais|french|🇫🇷/gi, "") : text))) return 0;
  return /\b(multi|dual ?audio)\b/i.test(text) ? 1 : 2;
}

/* ---------- Lecture des fichiers SRT, VTT et ASS ---------- */
const seconds = text => {
  const parts = text.trim().replace(",", ".").split(":").map(Number);
  return parts.reduce((total, part) => total * 60 + part, 0);
};
export function decode(bytes) {
  try { return new TextDecoder("utf-8", { fatal: true }).decode(bytes); }
  catch { return new TextDecoder(bytes[0] === 0xff && bytes[1] === 0xfe ? "utf-16le" : "windows-1252").decode(bytes); }
}
export function parseSubtitles(source) {
  const text = source.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n"), cues = [];
  if (/^\[Script Info\]/im.test(text)) {
    const events = text.slice(text.search(/^\[Events\]/im));
    const format = (/^Format:(.*)$/im.exec(events)?.[1] || "Layer,Start,End,Style,Name,MarginL,MarginR,MarginV,Effect,Text").split(",").map(name => name.trim().toLowerCase());
    for (const [, line] of events.matchAll(/^Dialogue:(.*)$/gim)) {
      const fields = line.split(","), body = fields.slice(format.length - 1).join(",");
      if (/\\p[1-9]/.test(body)) continue; // dessin vectoriel, pas du texte
      cues.push({ start: seconds(fields[format.indexOf("start")] || ""), end: seconds(fields[format.indexOf("end")] || ""), text: body.replace(/\{[^}]*\}/g, "").replace(/\\N/gi, "\n").replace(/\\h/g, " ").trim() });
    }
  } else {
    for (const block of text.split(/\n[ \t]*\n/)) {
      const match = /((?:\d+:)?\d{1,2}:\d{1,2}[.,]\d{1,3})[ \t]*-->[ \t]*((?:\d+:)?\d{1,2}:\d{1,2}[.,]\d{1,3})[^\n]*\n([\s\S]*)/.exec(block);
      if (match) cues.push({ start: seconds(match[1]), end: seconds(match[2]), text: match[3].replace(/\{\\[^}]*\}/g, "").trim() });
    }
  }
  return cues.filter(cue => cue.text && cue.end > cue.start).sort((a, b) => a.start - b.start);
}
/** Mêmes règles que SubtitleSdhFilter : bruitages et noms des personnages retirés. */
export function stripSdh(text) {
  return text.replace(/^([ \t]*-[ \t]*)?(?:[A-Za-z0-9 ()'#.,]+|\[[^\]\r\n]*\]):(?=\s|$)[ \t]*/gm, "$1").replace(/\[[^\]]*\][ \t]*/g, "")
    .replace(/\((?=[A-Za-z0-9 '#.,"\\\-\r\n]*\))(?![0-9]*\))[^)]*\)[ \t]*/g, "").split("\n").filter(line => /[^\s-]/.test(line)).join("\n");
}
export async function loadSubtitles(url) {
  let response;
  try { response = await fetch(url.replace(/^http:/, "https:"), { credentials: "omit", signal: AbortSignal.timeout(20000) }); }
  catch { throw new Error("Ce sous-titre refuse les navigateurs. Essayez-en un autre."); }
  if (!response.ok) throw new Error("Ce sous-titre n'est plus disponible.");
  return parseSubtitles(decode(new Uint8Array(await response.arrayBuffer())));
}

/* ---------- Affichage ---------- */
/** Couleur #AARRGGBB des applications, en CSS. */
export function argb(value) {
  const [alpha, red, green, blue] = (/^#([0-9a-f]{8})$/i.exec(value || "")?.[1] || "FFFFFFFF").match(/../g).map(part => parseInt(part, 16));
  return `rgba(${red},${green},${blue},${Math.round(alpha / 2.55) / 100})`;
}
/**
 * Sous-titres de Kovelyx. Ils sont dessinés dans layer, à la place exacte choisie dans les réglages.
 * La piste de la vidéo prend le relais dans le plein écran de l'iPhone, où la page n'est plus visible (native).
 */
export class SubtitleTrack {
  constructor(video, layer) {
    this.track = video.addTextTrack("subtitles", "Kovelyx", "fr"); this.track.mode = "disabled"; this.layer = layer; this.source = []; this.delay = 0; this.native = false;
    this.track.addEventListener("cuechange", () => this.paint());
  }
  set(cues) { this.source = cues; this.draw(); }
  draw(style = this.style) {
    this.style = style;
    this.track.mode = "hidden";
    for (const cue of [...this.track.cues || []]) this.track.removeCue(cue);
    for (const { start, end, text } of this.source) {
      const shown = style?.sdh ? stripSdh(text) : text;
      if (!shown || end + this.delay <= 0) continue;
      this.track.addCue(new VTTCue(Math.max(0, start + this.delay), end + this.delay, shown.replace(/<(?!\/?[ibu]>)[^>]*>/gi, "")));
    }
    this.track.mode = !this.source.length ? "disabled" : this.native ? "showing" : "hidden";
    this.paint();
  }
  paint() {
    const cues = this.source.length && !this.native ? [...this.track.activeCues || []] : [];
    this.layer?.replaceChildren(...cues.map(cue => { const line = document.createElement("p"), text = document.createElement("span"); text.append(cue.getCueAsHTML()); line.append(text); return line; }));
  }
}
let sheet = null;
/** Taille donnée par rapport à une image de 720 lignes, comme dans l'application PC. */
export function styleRule({ font, bottom, text, background, outline, outlineColor, bold }) {
  const size = Number(font) / 3, border = argb(outlineColor), weight = bold ? 700 : 400;
  return `.soustitres{bottom:${Number(bottom) / 2}%;font-size:min(${size.toFixed(2)}cqh,${(size * 0.76).toFixed(2)}cqw);color:${argb(text)};font-weight:${weight};-webkit-text-stroke:${outline ? `.12em ${border}` : "0"}}`
    + `.soustitres span{background:${background}}`
    + `video::cue{font-size:${Math.round(size / 5 * 100)}%;color:${argb(text)};background:${background};text-shadow:${outline ? `-1px -1px 1px ${border},1px -1px 1px ${border},-1px 1px 1px ${border},1px 1px 2px ${border}` : "none"};font-weight:${weight}}`;
}
export function applySubtitleStyle(style) {
  if (!sheet) { sheet = new CSSStyleSheet(); document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet]; }
  sheet.replaceSync(styleRule(style));
}
