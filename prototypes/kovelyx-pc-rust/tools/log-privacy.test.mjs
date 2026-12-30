// Check log calls before they reach the redacting sink in nuvio_net::log_privacy.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
// Check coverage per source tree so calls in one crate cannot mask a skipped tree.
// The tracking crate currently has no log calls. Scan it as it evolves.
const sourceRoots = [
  ["crates", 75],
  ["apps/desktop-gpui/shared/src", 100],
  ["apps/desktop-gpui/src", 8],
  ["apps/desktop-gpui/party/src", 1],
  ["apps/desktop-gpui/tracking/src", 0],
];
const FORBIDDEN =
  "password|passwd|api_?key|access_token|refresh_token|auth_token|user_token|secret|credential|user_?name|e?mail|profile_name|headers|source_url|manifest_url|stream_url|nzb_url|server_url|nzb_servers|server_address";

// LOG-09: a release shows as its code (`log_releases::release_label`) and a media server's library
// as its number; only `debug` lines may name a release.
const FORBIDDEN_NAMES =
  "release_name|torrent_name|library_name|file_?name|library\\.name|stream\\.(?:name|title|description)|title|label\\(\\)";

function rustFiles(folder) {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) return entry.name === "tests" || entry.name === "target" ? [] : rustFiles(path);
    return entry.name.endsWith(".rs") && !entry.name.endsWith("_tests.rs") ? [path] : [];
  });
}

/** Every `log::<level>!(…)` call of `source`, with its line. */
function logCalls(source) {
  const calls = [];
  for (const match of source.matchAll(/\blog::(?:trace|debug|info|warn|error|log)!\s*\(/g)) {
    let depth = 1;
    let index = match.index + match[0].length;
    let inString = false;
    for (; index < source.length && depth > 0; index += 1) {
      const character = source[index];
      if (inString) {
        if (character === "\\") index += 1;
        else if (character === '"') inString = false;
      } else if (character === '"') inString = true;
      else if (character === "(") depth += 1;
      else if (character === ")") depth -= 1;
    }
    calls.push({ text: source.slice(match.index, index), line: source.slice(0, match.index).split("\n").length });
  }
  return calls;
}

/** What `call` prints: the names captured in its strings and its arguments, redacted ones aside. */
function printed(call) {
  const captured = [...call.matchAll(/"(?:[^"\\]|\\.)*"/g)].flatMap((text) =>
    [...text[0].matchAll(/\{([a-z_][a-z0-9_.]*)/gi)].map((name) => name[1]),
  );
  const args = call
    .replace(/"(?:[^"\\]|\\.)*"/g, '""')
    .replace(/(?:redact_[a-z_]+|release_label|build_label)\([^)]*\)/g, "")
    // How long the response headers took.
    .replaceAll("timing.headers.as_millis()", "");
  return `${captured.join(" ")} ${args}`;
}

/** The app's log calls whose `printed` text matches `forbidden`. */
function offending(forbidden, applies = () => true) {
  const found = [];
  for (const [folder, minimum] of sourceRoots) {
    let calls = 0;
    for (const path of rustFiles(join(root, folder))) {
      const source = readFileSync(path, "utf8");
      for (const call of logCalls(source).filter(({ text }) => applies(text))) {
        calls += 1;
        const hit = printed(call.text).match(forbidden);
        if (hit) found.push(`${relative(root, path)}:${call.line} ${hit[0]}`);
      }
    }
    assert.ok(calls >= minimum, `${folder}: expected at least ${minimum} log calls, found ${calls}`);
  }
  return found;
}

test("no log call names a credential, an account or a raw source", () => {
  assert.deepEqual(offending(new RegExp(`(?<![a-z0-9])(?:${FORBIDDEN})(?![a-z0-9_])`, "i")), []);
});

test("no log call above debug names a release or a media server library", () => {
  const forbidden = new RegExp(`(?<![a-z0-9_])(?:${FORBIDDEN_NAMES})(?![a-z0-9_])`, "i");
  assert.deepEqual(offending(forbidden, (call) => !/^log::(?:debug|trace)!/.test(call)), []);
  // Nor a label written for one.
  for (const [folder] of sourceRoots) {
    for (const path of rustFiles(join(root, folder))) {
      const runtime = readFileSync(path, "utf8").split("#[cfg(test)]")[0];
      assert.doesNotMatch(runtime, /release=\\"\{/, relative(root, path));
    }
  }
  const flagged = (source) => logCalls(source).some((call) => forbidden.test(printed(call.text)));
  assert.ok(flagged('log::info!("in library {library_name}");'));
  assert.ok(flagged('log::info!("trying {}", playable.label());'));
  assert.ok(flagged('log::info!("open {}", stream.title.as_deref().unwrap_or_default());'));
  assert.ok(!flagged('log::info!("trying {}", release_label(&stream));'));
});

test("the guard sees inline captures, fields and calls over several lines", () => {
  const forbidden = new RegExp(`(?<![a-z0-9])(?:${FORBIDDEN})(?![a-z0-9_])`, "i");
  const flagged = (source) => logCalls(source).some((call) => forbidden.test(printed(call.text)));
  assert.ok(flagged('log::info!("signed in as {username}");'));
  assert.ok(flagged('log::warn!(\n  target: "x",\n  "open {} (a)",\n  request.source_url\n);'));
  assert.ok(!flagged('log::warn!("open {}", nuvio_net::redact_url(&request.source_url));'));
  assert.ok(!flagged('log::warn!("the password was refused: {error}");'));
});

test("the log file is written by the redacting sink only", () => {
  const source = readFileSync(join(root, "apps/desktop-gpui/shared/src/logging.rs"), "utf8");
  const runtime = source.slice(0, source.indexOf("#[cfg(test)]"));
  assert.equal(runtime.match(/\.write_line\(/g)?.length, 1);
  assert.match(runtime, /redact_line\(&replace_home\(/);
  assert.match(runtime, /if !is_verbose\(&line\) \{\s*line = hide_releases\(&line\);/);
  assert.match(runtime, /observe_secrets\(protect_credentials\)/);
});
