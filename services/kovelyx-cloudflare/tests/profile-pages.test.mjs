import assert from "node:assert/strict";
import {test} from "node:test";
import {DatabaseSync} from "node:sqlite";
import {createLocalD1} from "../portable/sqlite-d1.mjs";
import {decodeProfileCursor, readProfilePage} from "../src/profile-pages.mjs";

test("profile scan handles equal keys across categories, exact boundaries and tombstones", async () => {
  const sqlite = new DatabaseSync(":memory:");
  try {
    sqlite.exec("CREATE TABLE kv_sync(owner_id,profile_id,category,item_key,payload,revision,deleted,updated_at,PRIMARY KEY(owner_id,profile_id,category,item_key))");
    const insert = sqlite.prepare("INSERT INTO kv_sync VALUES(?,?,?,?, '{}', 3, 1, 0)");
    for (const [owner, profile] of [["alice","a"], ["alice","b"], ["bob","a"]]) {
      for (const category of ["library","catalogues","watched_items"]) {
        for (const key of ["a", "é/📺?", "\uFEFFclé"]) insert.run(owner, profile, category, key);
      }
    }
    const db = createLocalD1(sqlite);
    for (const limit of [1,2,3,6,25]) {
      const expected = sqlite.prepare("SELECT category,item_key AS itemKey,deleted FROM kv_sync WHERE owner_id='alice' AND profile_id='a' AND category!='catalogues' ORDER BY category,item_key").all();
      const result = [];
      let token = "start";
      do {
        const {rows,nextCursor} = await readProfilePage(db,"alice","a",decodeProfileCursor(token),limit);
        assert.ok(rows.length && rows.length <= limit);
        for (const {category,itemKey,deleted} of rows) result.push({category,itemKey,deleted});
        assert.ok(result.length <= expected.length);
        token = nextCursor;
      } while (token);
      assert.deepEqual(result, expected.map(row => ({...row})));
    }
    for (const token of ["","0-","9-61","1-c3","1-XXX","1-"+"41".repeat(201)]) {
      assert.equal(decodeProfileCursor(token), null);
    }
  } finally { sqlite.close(); }
});

test("history pagination skips other profile settings and preserves original cursor indices", async () => {
  const sqlite = new DatabaseSync(":memory:");
  try {
    sqlite.exec("CREATE TABLE kv_sync(owner_id,profile_id,category,item_key,payload,revision,deleted,updated_at,PRIMARY KEY(owner_id,profile_id,category,item_key))");
    const insert = sqlite.prepare("INSERT INTO kv_sync VALUES('a','p',?,?, '{}', 3, 0, 0)");
    for (const category of ["addons", "preferences", "library", "watch_progress", "watched_items", "profile_settings", "plugins", "favorites"]) {
      for (let i=0; i<25; i++) insert.run(category, "title-" + i);
    }
    const db = createLocalD1(sqlite);
    let cursor = "start";
    for (const [category, prefix] of [["library","2-"], ["watch_progress","6-"], ["watched_items",null]]) {
      const page = await readProfilePage(db, "a", "p", decodeProfileCursor(cursor), 25, true);
      assert.equal(page.rows.length, 25);
      assert.ok(page.rows.every(row => row.category === category));
      cursor = page.nextCursor;
      assert.equal(cursor?.slice(0,2) ?? null, prefix);
    }
    const full = await readProfilePage(db, "a", "p", decodeProfileCursor("start"), 25);
    assert.ok(full.rows.every(row => row.category === "addons"));
  } finally { sqlite.close(); }
});
