// Imports the NuvioDesktop Compose string resources (`7ecfd69ec`) into the desktop UI JSON
// dictionaries (`assets/i18n/<language>.json`).
//
// Usage: node tools/import-i18n.mjs [upstreamRepoPath] [commit] [language]

import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const upstream = process.argv[2] ?? resolve("..", "NuvioDesktop");
const commit = process.argv[3] ?? "7ecfd69ec";
const onlyLanguage = process.argv[4] ?? null;

const LANGUAGES = {
  ar: "values-ar",
  bn: "values-bn",
  bg: "values-bg",
  hr: "values-hr",
  cs: "values-cs",
  nl: "values-nl",
  en: "values",
  fr: "values-fr",
  de: "values-de",
  el: "values-el",
  he: "values-he",
  hu: "values-hu",
  id: "values-id",
  it: "values-it",
  pl: "values-pl",
  "pt-BR": "values-pt-rBR",
  pt: "values-pt",
  ro: "values-ro",
  ru: "values-ru",
  sk: "values-sk",
  sl: "values-sl",
  es: "values-es",
  tr: "values-tr",
  uk: "values-uk",
  ur: "values-ur",
  nb: "values-nb",
  ja: "values-ja",
  vi: "values-vi",
  zh: "values-zh",
  "zh-Hant": "values-b+zh+Hant",
  ta: "values-ta",
};

function gitShow(path) {
  try {
    return execFileSync("git", ["show", `${commit}:${path}`], {
      cwd: upstream,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
  } catch {
    return null;
  }
}

function gitList(directory) {
  try {
    return execFileSync(
      "git",
      ["ls-tree", "--name-only", commit, `composeApp/src/commonMain/composeResources/${directory}/`],
      { cwd: upstream, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
    )
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.endsWith(".xml"));
  } catch {
    return [];
  }
}

function decodeXml(value) {
  let text = value;
  const numeric = /&#(x?)([0-9a-fA-F]+);/g;
  text = text.replace(numeric, (_, hex, digits) =>
    String.fromCodePoint(Number.parseInt(digits, hex ? 16 : 10)),
  );
  text = text
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, "&");
  // Compose resources use XML; Android-style backslash escapes appear in a few strings.
  text = text
    .replace(/\\'/g, "'")
    .replace(/\\"/g, '"')
    .replace(/\\n/g, "\n")
    .replace(/\\t/g, "\t")
    .replace(/\\u([0-9a-fA-F]{4})/g, (_, hex) =>
      String.fromCharCode(Number.parseInt(hex, 16)),
    );
  return text;
}

function parseStrings(xml) {
  const result = {};
  const stringPattern = /<string\s+name="([^"]+)"[^>]*>([\s\S]*?)<\/string>/g;
  for (const match of xml.matchAll(stringPattern)) {
    result[match[1]] = decodeXml(match[2]);
  }
  const pluralPattern = /<plurals\s+name="([^"]+)"[^>]*>([\s\S]*?)<\/plurals>/g;
  for (const match of xml.matchAll(pluralPattern)) {
    const forms = {};
    const itemPattern = /<item\s+quantity="([^"]+)"[^>]*>([\s\S]*?)<\/item>/g;
    for (const item of match[2].matchAll(itemPattern)) {
      forms[item[1]] = decodeXml(item[2]);
    }
    result[match[1]] = forms;
  }
  return result;
}

// Port-only English strings with no upstream key, kept by every regeneration; the other locales
// fall back to English. Each one is recorded in docs/archive/PARITY_LEDGER.md.
const PORT_ONLY_EN = {
  // Destructive operations audit fixes (2026-12-18): sign-out / account deletion confirmations.
  settings_account_downloads_deleted_warning: "The downloaded videos on this device will be deleted.",
};

const outDir = resolve("assets/i18n");
mkdirSync(outDir, { recursive: true });

for (const [code, directory] of Object.entries(LANGUAGES)) {
  if (onlyLanguage !== null && code !== onlyLanguage) continue;
  const files = gitList(directory).sort();
  const strings = {};
  for (const file of files) {
    const xml = gitShow(file);
    if (xml) Object.assign(strings, parseStrings(xml));
  }
  if (code === "en") Object.assign(strings, PORT_ONLY_EN);
  writeFileSync(
    resolve(outDir, `${code}.json`),
    `${JSON.stringify(strings, null, 0)}\n`,
    "utf8",
  );
  console.log(`${code}: ${Object.keys(strings).length} strings`);
}
