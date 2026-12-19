const categories = ["addons", "favorites", "library", "plugins", "preferences",
  "profile_settings", "watch_progress", "watched_items"];

const historyCategories = new Set(["library", "watch_progress", "watched_items"]);

export function decodeProfileCursor(cursor) {
  if (cursor === "start") return {index: 0, key: ""};
  const match = /^([0-7])-((?:[0-9a-f]{2}){1,800})$/.exec(cursor);
  if (!match) return null;
  try {
    const bytes = Uint8Array.from(match[2].match(/../g), hex => parseInt(hex, 16));
    const key = new TextDecoder("utf-8", {fatal: true, ignoreBOM: true}).decode(bytes);
    return key.length <= 200 ? {index: Number(match[1]), key} : null;
  } catch {
    return null;
  }
}

// Equality on category lets SQLite seek directly in the existing composite primary key.
export async function readProfilePage(db, owner, profile, cursor, limit, historyOnly = false) {
  const rows = [];
  for (let i = cursor.index; i < categories.length && rows.length <= limit; i++) {
    // Keep absolute category indices so existing cursors and clients remain compatible.
    if (historyOnly && !historyCategories.has(categories[i])) continue;
    const key = i === cursor.index ? cursor.key : "";
    const page = await db.prepare(
      "SELECT category,item_key AS itemKey,payload,revision,deleted,updated_at AS updatedAt " +
      "FROM kv_sync WHERE owner_id=? AND profile_id=? AND category=? AND item_key>? " +
      "ORDER BY item_key LIMIT ?"
    ).bind(owner, profile, categories[i], key, limit + 1 - rows.length).all();
    rows.push(...page.results);
  }
  let nextCursor = null;
  if (rows.length > limit) {
    rows.pop();
    const last = rows[rows.length - 1];
    const hex = Array.from(new TextEncoder().encode(last.itemKey), b => b.toString(16).padStart(2, "0")).join("");
    nextCursor = categories.indexOf(last.category) + "-" + hex;
  }
  return {rows, nextCursor};
}
