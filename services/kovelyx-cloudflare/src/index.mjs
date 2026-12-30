import {handleCatalogueAccess} from './catalogue-access.mjs';
import {decodeProfileCursor, readProfilePage} from "./profile-pages.mjs";
import {handleProfileMedia,MAX_PROFILE_MEDIA_BYTES} from "./profile-media.mjs";
import {handleProfilePin} from "./profile-pin.mjs";
import {handleCatalogueManifest,handleCatalogueChunk,catalogueKinds,cataloguePrefix} from "./catalogue-sync.mjs";
import { betterAuth } from "better-auth";
import { APIError } from "better-auth/api";
import { privateOwnerId, registrationsOpen, permitsAccount } from "./account-access.mjs";
import { bearer } from "better-auth/plugins";
import { jsonResponse, validProfileName, validProfileId, validSyncOffset, validSyncInput, isAllowedOrigin } from "./contract.mjs";

function corsHeaders(origin) {
  return origin === "https://anderson76389.github.io"
    ? { "access-control-allow-origin": origin,
        "access-control-allow-headers": "content-type, authorization, if-match",
        "access-control-allow-methods": "GET, POST, PUT, PATCH, DELETE, OPTIONS",
        "access-control-expose-headers": "set-auth-token, x-kovelyx-media-version, retry-after",
        "vary": "Origin" }
    : {};
}
async function readJson(request) {
  if (Number(request.headers.get("content-length") || 0) > 35000) return null;
  const text = await request.text();
  if (text.length > 35000) return null;
  try { return JSON.parse(text); } catch { return null; }
}
function makeAuth(request, env) {
  if (!env.BETTER_AUTH_SECRET || env.BETTER_AUTH_SECRET.length < 32)
    throw new Error("BETTER_AUTH_SECRET missing or too short");
  return betterAuth({
    database: env.AUTH_DB ?? env.DB,
    baseURL: new URL(request.url).origin,
    secret: env.BETTER_AUTH_SECRET,
    trustedOrigins: ["https://anderson76389.github.io", new URL(request.url).origin],
    // Sinon la structure de la base est relue à chaque requête (environ 14 lectures D1).
    // /ready et les migrations la vérifient déjà.
    advanced: { database: { validateSchema: false } },
    emailAndPassword: {
      enabled: true,
      disableSignUp: !registrationsOpen(env),
      requireEmailVerification: false,
      minPasswordLength: 12,
      maxPasswordLength: 128
    },
    rateLimit: {
      enabled: true,
      window: 60,
      max: 30,
      storage: "database",
      customRules: {
        "/sign-in/email": {window: 60, max: 5},
        "/sign-up/email": {window: 600, max: 3}
      }
    },
    // A valid password belonging to a different registered account is not
    // sufficient to establish a session on the private owner deployment.
    databaseHooks: {
      session: {
        create: {
          before: async session => {
            if (!permitsAccount(env, session.userId))
              throw new APIError("FORBIDDEN", {message:"Accès au compte Kovelyx non autorisé"});
            return {data:session};
          }
        }
      }
    },
    plugins: [bearer()]
  });
}
async function authenticatedUser(auth, request) {
  const bearer = request.headers.get("authorization") || "";
  if (!/^Bearer [a-zA-Z0-9._~+/-]+={0,2}$/.test(bearer)) return null;
  const data = await auth.api.getSession({headers: request.headers});
  return data?.user || null;
}
async function ownedProfile(env, userId, profileId) {
  return env.DB.prepare("SELECT id FROM kv_profiles WHERE id=? AND owner_id=?")
    .bind(profileId, userId).first();
}
// Bounded revision-aware writes: one authentication and one D1 batch for many
// episodes. A CAS conflict remains a conflict, never a blind overwrite.
async function handleSyncBatch(request, env, user) {
  if (request.method !== "POST") return jsonResponse({error:"Méthode interdite"},405);
  const maxBytes = 262144;
  if (Number(request.headers.get("content-length") || 0) > maxBytes)
    return jsonResponse({error:"Lot trop volumineux"},413);
  const text = await request.text();
  if (new TextEncoder().encode(text).length > maxBytes)
    return jsonResponse({error:"Lot trop volumineux"},413);
  let body;
  try { body = JSON.parse(text); } catch { return jsonResponse({error:"Lot invalide"},400); }
  const items = body?.items;
  if (!validProfileId(body?.profileId) || !Array.isArray(items) || items.length < 1 || items.length > 25)
    return jsonResponse({error:"Lot invalide"},400);
  const keys = new Set();
  for (const item of items) {
    if (!item || !["watch_progress","watched_items"].includes(item.category) ||
        !validSyncInput({...item,profileId:body.profileId}))
      return jsonResponse({error:"Modification invalide"},400);
    const key = item.category + "|" + item.itemKey;
    if (keys.has(key)) return jsonResponse({error:"Modification en double"},400);
    keys.add(key);
  }
  if (!await ownedProfile(env,user.id,body.profileId))
    return jsonResponse({error:"Profil introuvable"},404);
  const now = Date.now();
  const statements = items.map(item => item.revision === 0
    ? env.DB.prepare(
      "INSERT OR IGNORE INTO kv_sync "+
      "(owner_id,profile_id,category,item_key,payload,revision,deleted,updated_at) VALUES (?,?,?,?,?,1,?,?)"
      ).bind(user.id,body.profileId,item.category,item.itemKey,JSON.stringify(item.payload),item.deleted?1:0,now)
    : env.DB.prepare(
      "UPDATE kv_sync SET payload=?,revision=revision+1,deleted=?,updated_at=? "+
      "WHERE owner_id=? AND profile_id=? AND category=? AND item_key=? AND revision=?"
      ).bind(JSON.stringify(item.payload),item.deleted?1:0,now,user.id,body.profileId,
        item.category,item.itemKey,item.revision));
  const results = await env.DB.batch(statements);
  const conflicts = results.flatMap((result,index) => Number(result.meta?.changes || 0) > 0 ? [] : [index]);
  // Other valid CAS writes may have succeeded. Clients retain all pending
  // mutations and reconcile fresh revisions on a conflict.
  if (conflicts.length) return jsonResponse({error:"Conflit de synchronisation",conflicts},409);
  return jsonResponse({written:items.length});
}
async function handleSync(request, env, user, url) {
  if (request.method === "GET") {
    const profileId = url.searchParams.get("profileId") || "";
    if (!validProfileId(profileId) || !await ownedProfile(env, user.id, profileId))
      return jsonResponse({error:"Profil introuvable"},404);
    // Opt-in delta protocol; old clients keep the existing offset API.
    // The cursor is assigned by SQLite triggers, not by client/wall clocks.
    if (url.searchParams.get("mode") === "delta") {
      const raw = url.searchParams.get("since") || "0";
      if (!/^(0|[1-9][0-9]{0,15})$/.test(raw) || !Number.isSafeInteger(Number(raw)) ||
          url.searchParams.has("snapshotKind") || url.searchParams.has("snapshotHash"))
        return jsonResponse({error:"Curseur delta invalide"},400);
      const since = Number(raw);
      let result;
      try {
        result = await env.DB.prepare(
          "SELECT category,item_key AS itemKey,payload,revision,deleted,updated_at AS updatedAt,sync_seq AS syncSeq "+
          "FROM kv_sync WHERE owner_id=? AND profile_id=? AND sync_seq>? "+
          "AND category<>'catalogues' ORDER BY sync_seq LIMIT 26"
        ).bind(user.id,profileId,since).all();
      } catch (error) {
        // Existing databases may still run the schema before migration 0006.
        if (![error?.message, error?.cause?.message].some(message => /no such column: (?:kv_sync\.)?sync_seq\b/i.test(message))) throw error;
      }
      if (result) {
        const rows = result.results || [];
        // A restored database can have an older cursor. Force a full snapshot
        // instead of leaving the client permanently above the current high-water.
        if (!rows.length && since > 0) {
          const high = await env.DB.prepare(
            "SELECT COALESCE(MAX(sync_seq),0) AS seq FROM kv_sync WHERE owner_id=? AND profile_id=?"
          ).bind(user.id,profileId).first();
          if (Number(high?.seq || 0) < since)
            return jsonResponse({syncVersion:1,items:[],nextSince:0,partial:false,reset:true});
        }
        const items = rows.slice(0,25).map(row => ({
          ...row,payload:JSON.parse(row.payload),deleted:row.deleted===1
        }));
        return jsonResponse({
          syncVersion:1,items,
          nextSince:items.length ? items[items.length-1].syncSeq : since,
          partial:rows.length>25
        });
      }
    }
    const requestedOffset = url.searchParams.get("offset") || "0";
    if (!validSyncOffset(requestedOffset)) return jsonResponse({error:"Curseur invalide"},400);
    const offset = Number(requestedOffset);
    const requestedLimit = url.searchParams.get("limit") || "25";
    if (!/^(?:[1-9]|1[0-9]|2[0-5])$/.test(requestedLimit))
      return jsonResponse({error:"Limite invalide"},400);
    const limit = Number(requestedLimit);
    const kind=url.searchParams.get('snapshotKind'),hash=url.searchParams.get('snapshotHash');
    const filtered=kind!==null || hash!==null;
    if(filtered && (!catalogueKinds.has(kind)|| !/^[a-f0-9]{64}$/.test(hash||'')))
      return jsonResponse({error:'Version de catalogue invalide'},400);
    if (!filtered && url.searchParams.get("mode") === "collection-settings") {
      const result = await env.DB.prepare(
        "SELECT category,item_key AS itemKey,payload,revision,deleted,updated_at AS updatedAt " +
        "FROM kv_sync WHERE owner_id=? AND profile_id=? AND (category,item_key) IN " +
        "(('preferences','catalogue_collections'),('preferences','catalogue_layout'),('profile_settings','visual_custom_poster_v1'),('profile_settings','metadata_language_v1')) " +
        "ORDER BY category,item_key LIMIT ? OFFSET ?"
      ).bind(user.id,profileId,limit+1,offset).all();
      const rows = result.results || [];
      const partial = rows.length > limit;
      return jsonResponse({items:rows.slice(0,limit).map(row=>({...row,payload:JSON.parse(row.payload),deleted:row.deleted===1})),
        limit,offset,nextOffset:partial ? offset+limit : null,partial});
    }
    if (!filtered && url.searchParams.has("profileCursor")) {
      const cursor = decodeProfileCursor(url.searchParams.get("profileCursor"));
      if (!cursor) return jsonResponse({error:"Curseur de profil invalide"},400);
      const historyOnly = url.searchParams.get("mode") === "history";
      const {rows, nextCursor} = await readProfilePage(env.DB, user.id, profileId, cursor, limit, historyOnly);
      return jsonResponse({
        items: rows.map(row => ({...row, payload: JSON.parse(row.payload), deleted: row.deleted === 1})),
        limit, offset, nextCursor, nextOffset: nextCursor ? offset + limit : null, partial: !!nextCursor
      });
    }
    const condition=filtered ? " AND category='catalogues' AND deleted=0 AND item_key>=? AND item_key<?" :
      " AND category IN ('addons','favorites','library','plugins','preferences','profile_settings','watch_progress','watched_items')";
    // 25 x 32 KiB fits under the native clients' 1 MiB response ceiling.
    const result = await env.DB.prepare(
      "SELECT category, item_key AS itemKey, payload, revision, deleted, updated_at AS updatedAt "+
      "FROM kv_sync WHERE owner_id=? AND profile_id=?"+condition+" ORDER BY category, item_key LIMIT ? OFFSET ?"
    ).bind(user.id,profileId,...(filtered?[cataloguePrefix(kind,hash),cataloguePrefix(kind,hash)+'~']:[]),limit+1,offset).all();
    const rows = result.results || [];
    const partial = rows.length > limit;
    return jsonResponse({
      items: rows.slice(0,limit).map(row => ({
        ...row, payload: JSON.parse(row.payload), deleted: row.deleted === 1
      })),
      limit,
      offset,
      nextOffset: partial ? offset + limit : null,
      partial
    });
  }
  if (request.method !== "POST") return jsonResponse({error:"Méthode interdite"},405);
  const body = await readJson(request);
  if(body?.category==='catalogues' && body.itemKey?.startsWith('snapshot:'))
    return jsonResponse({error:'Utiliser le transfert de catalogues'},400);
  if(body?.category==='preferences' && ['catalogue_collections','catalogue_layout'].includes(body.itemKey))
    return jsonResponse({error:'Utiliser la publication complète du catalogue'},400);
  if (!validSyncInput(body)) return jsonResponse({error:"Données invalides ou trop volumineuses"},400);
  if (!await ownedProfile(env, user.id, body.profileId))
    return jsonResponse({error:"Profil introuvable"},404);
  const now = Date.now();
  const payload = JSON.stringify(body.payload);
  if (body.revision === 0) {
    const inserted = await env.DB.prepare(
      "INSERT OR IGNORE INTO kv_sync "+
      "(owner_id,profile_id,category,item_key,payload,revision,deleted,updated_at) "+
      "VALUES (?,?,?,?,?,1,?,?)"
    ).bind(user.id, body.profileId, body.category, body.itemKey, payload, body.deleted ? 1 : 0, now).run();
    if (Number(inserted.meta?.changes || 0) > 0) return jsonResponse({revision:1,updatedAt:now},201);
  } else {
    const updated = await env.DB.prepare(
      "UPDATE kv_sync SET payload=?, revision=revision+1,deleted=?,updated_at=? "+
      "WHERE owner_id=? AND profile_id=? AND category=? AND item_key=? AND revision=?"
    ).bind(payload, body.deleted ? 1 : 0, now, user.id, body.profileId, body.category,
      body.itemKey, body.revision).run();
    if (Number(updated.meta?.changes || 0) > 0) return jsonResponse({revision:body.revision+1,updatedAt:now});
  }
  const latest = await env.DB.prepare(
    "SELECT revision,updated_at AS updatedAt FROM kv_sync "+
    "WHERE owner_id=? AND profile_id=? AND category=? AND item_key=?"
  ).bind(user.id, body.profileId, body.category, body.itemKey).first();
  return jsonResponse({error:"Conflit de synchronisation",current:latest},409);
}
async function handleProfiles(request,env,user,url) {
  if (request.method === "GET") {
    const result = await env.DB.prepare(
      "SELECT p.id,p.display_name AS displayName,p.avatar_path AS avatarPath,"+
      "p.background_path AS backgroundPath,p.created_at AS createdAt,p.updated_at AS updatedAt,"+
      "EXISTS(SELECT 1 FROM kv_profile_pins pin WHERE pin.owner_id=p.owner_id AND pin.profile_id=p.id) AS pinEnabled "+
      "FROM kv_profiles p WHERE p.owner_id=? ORDER BY p.created_at ASC LIMIT 8"
    ).bind(user.id).all();
    return jsonResponse({profiles:(result.results || []).map(row => ({
      ...row,pinEnabled:row.pinEnabled===1
    }))});
  }
  if (request.method === "PATCH" || request.method === "DELETE") {
    const profileId = url.searchParams.get("profileId");
    if (!validProfileId(profileId) || !await ownedProfile(env, user.id, profileId))
      return jsonResponse({error:"Profil introuvable"},404);
    if (request.method === "PATCH") {
      const body = await readJson(request);
      if (!validProfileName(body?.displayName))
        return jsonResponse({error:"Nom de profil invalide"},400);
      const now = Date.now();
      await env.DB.prepare(
        "UPDATE kv_profiles SET display_name=?,updated_at=? WHERE id=? AND owner_id=?"
      ).bind(body.displayName.trim(),now,profileId,user.id).run();
      return jsonResponse({profile:{id:profileId,displayName:body.displayName.trim(),updatedAt:now}});
    }
    // Keep at least one usable profile; a delete cascades the owned sync data.
    const removed = await env.DB.prepare(
      "DELETE FROM kv_profiles WHERE owner_id=? AND id=? "+
      "AND (SELECT count(*) FROM kv_profiles WHERE owner_id=?)>1"
    ).bind(user.id,profileId,user.id).run();
    if (Number(removed.meta?.changes || 0) < 1)
      return jsonResponse({error:"Le dernier profil ne peut pas être supprimé"},409);
    return jsonResponse({deleted:true,id:profileId});
  }
  if (request.method !== "POST") return jsonResponse({error:"Méthode interdite"},405);
  const body = await readJson(request);
  if (!validProfileName(body?.displayName)) return jsonResponse({error:"Nom de profil invalide"},400);
  const id = crypto.randomUUID();
  const now = Date.now();
  // Single atomic insertion enforces the 8-profile maximum also under concurrency.
  const inserted = await env.DB.prepare(
    "INSERT INTO kv_profiles(id,owner_id,display_name,created_at,updated_at) "+
    "SELECT ?,?,?,?,? WHERE (SELECT count(*) FROM kv_profiles WHERE owner_id=?)<8"
  ).bind(id,user.id,body.displayName.trim(),now,now,user.id).run();
  if (inserted.meta?.changes !== 1) return jsonResponse({error:"Maximum de huit profils"},409);
  return jsonResponse({profile:{id,displayName:body.displayName.trim(),createdAt:now}},201);
}

/** Etat technique du Worker, sans lire de donnees personnelles.
 * /health indique uniquement que le script HTTP repond ; /ready prouve en plus
 * que D1, le secret d'authentification et la migration des oeuvres vues existent.
 * Il ne remplace PAS un test authentifie entre appareils reels.
 */
async function productionReadiness(env) {
  const unavailable = () => jsonResponse({service:"Kovelyx Cloud",status:"not_ready"},503);
  if (!env.DB || !env.BETTER_AUTH_SECRET || env.BETTER_AUTH_SECRET.length < 32)
    return unavailable();
  try {
    // Un seul parcours du schéma, sans conserver un état de santé périmé.
    const {results} = await env.DB.prepare(
      `SELECT name,sql FROM sqlite_master WHERE
       (type='table' AND name IN ('user','session','account','kv_profiles','kv_sync',
       'kv_profile_media','kv_profile_media_chunks','kv_profile_media_uploads',
       'kv_profile_media_upload_chunks','kv_profile_pins'))
       OR (type='index' AND name='idx_kv_sync_cursor')`
    ).all();
    const schema = new Map(results.map(row => [row.name,row.sql]));
    if (!["user","session","account","kv_profiles","kv_profile_media_uploads",
          "kv_profile_media_upload_chunks","kv_profile_pins"].every(name=>schema.has(name)) ||
        !schema.get("kv_sync")?.includes("'watched_items'") ||
        !schema.get("kv_profile_media")?.includes("18000000") ||
        !schema.get("kv_profile_media_chunks")?.includes("0 AND 34")) return unavailable();
    const cursor = schema.has("idx_kv_sync_cursor");
    if (!cursor && /\bsync_seq\b/i.test(schema.get("kv_sync"))) return unavailable();
    const owner=privateOwnerId(env);
    if(owner && !await env.DB.prepare('SELECT id FROM "user" WHERE id=?').bind(owner).first())
      return unavailable();
    return jsonResponse({
      service:"Kovelyx Cloud",provider:env.KOVELYX_PROVIDER || "Cloudflare D1",
      ownerOnly:Boolean(owner),registrationOpen:registrationsOpen(env),
      status:"ok",schema:"0004_profile_media_gifs",maxProfileMediaBytes:MAX_PROFILE_MEDIA_BYTES,catalogueSnapshotSchema:1,collectionLayoutSchema:1,metadataLanguageSchema:1,catalogueAccessSchema:1,tmdbLockSchema:1,profilePinSchema:1,syncDeltaSchema:cursor ? 1 : 0
    });
  } catch {
    return unavailable();
  }
}

export function discoveryDocument(origin) {
  return {
    version:1,service:"kovelyx",self_hosted:true,backend_url:origin,
    // Identifiant public exigé par le format des applications ; ce n'est pas une clé d'accès.
    publishable_key:"kovelyx-cloud",
    capabilities:{email_password_auth:true,tv_login:false}
  };
}

export default {
  async fetch(request, env) {
    const origin = request.headers.get("origin");
    const workerOrigin = new URL(request.url).origin;
    if (!isAllowedOrigin(origin, workerOrigin)) return jsonResponse({error:"Origine interdite"},403);
    const headers = corsHeaders(origin);
    if (request.method === "OPTIONS")
      return new Response(null,{status:204,headers});
    const respond = result => {
      const out = new Response(result.body,result);
      for (const [key,value] of Object.entries(headers)) out.headers.set(key,value);
      out.headers.set("cache-control","no-store");
      out.headers.set("x-content-type-options","nosniff");
      return out;
    };
    const url = new URL(request.url);
    if (url.pathname === "/health")
      return respond(jsonResponse({service:"Kovelyx Cloud",provider:env.KOVELYX_PROVIDER || "Cloudflare D1",status:"ok",version:"0.1.0"}));
    // Permet aux applications de vérifier ce serveur avant de s'y connecter.
    // Adresse publique uniquement : aucun secret ni information de compte.
    if (url.pathname === "/.well-known/kovelyx" && request.method === "GET")
      return respond(jsonResponse(discoveryDocument(workerOrigin)));
    // Ne jamais partager ce budget avec la synchronisation, les médias ou les profils.
    const probe = url.pathname === "/ready" && request.method === "GET" ? "ready"
      : url.pathname === "/api/auth/sign-in/email" && request.method === "POST" ? "login" : null;
    const ip = request.headers.get("CF-Connecting-IP");
    if (probe && ip && env.PUBLIC_PROBE_LIMIT) {
      try {
        const {success} = await env.PUBLIC_PROBE_LIMIT.limit({key:probe+":"+ip});
        if (!success) return respond(jsonResponse({error:"Trop de demandes, réessayez dans une minute"},429,{"retry-after":"60"}));
      } catch {
        // Le limiteur Better Auth reste actif si le service de limitation est indisponible.
        console.warn("Limiteur Cloudflare temporairement indisponible");
      }
    }
    if (url.pathname === "/ready" && request.method === "GET")
      return respond(await productionReadiness(env));
    if (!env.DB) return respond(jsonResponse({error:"D1 non configuré"},503));
    if (!env.BETTER_AUTH_SECRET || env.BETTER_AUTH_SECRET.length < 32)
      return respond(jsonResponse({error:"Secret serveur non configuré"},503));
    try {
      const auth = makeAuth(request,env);
      if (url.pathname.startsWith("/api/auth/")) {
        if (url.pathname === "/api/auth/sign-up/email" &&
            request.method === "POST" && !registrationsOpen(env))
          return respond(jsonResponse({error:"Inscriptions fermées"},403));
        // Existing sessions for a retired account must not access the auth
        // endpoints either. Keep sign-out available for revocation.
        if (privateOwnerId(env) && url.pathname !== "/api/auth/sign-out" &&
            (request.headers.has("authorization") || request.headers.has("cookie"))) {
          const session=await auth.api.getSession({headers:request.headers});
          if(session?.user && !permitsAccount(env,session.user.id))
            return respond(jsonResponse({error:"Authentification requise"},401));
        }
        return respond(await auth.handler(request));
      }
      if (!url.pathname.startsWith("/v1/")) return respond(jsonResponse({error:"Page introuvable"},404));
      const user = await authenticatedUser(auth,request);
      if (!user || !permitsAccount(env,user.id))
        return respond(jsonResponse({error:"Authentification requise"},401));
      if (url.pathname === "/v1/me" && request.method === "GET")
        return respond(jsonResponse({id:user.id,email:user.email,name:user.name}));
      if (url.pathname === "/v1/profiles") return respond(await handleProfiles(request,env,user,url));
      if (url.pathname === "/v1/profile-pin" || url.pathname === "/v1/profile-pin/verify" || url.pathname === "/v1/profile-pins")
        return respond(await handleProfilePin(request,env,user,url,readJson));
      if (url.pathname === "/v1/catalogue-access") return respond(await handleCatalogueAccess(request,env,user,url,readJson));
      if (url.pathname === "/v1/profile-media") return respond(await handleProfileMedia(request,env,user,url));
      if (url.pathname === "/v1/sync") return respond(await handleSync(request,env,user,url));
      if (url.pathname === "/v1/sync-batch") return respond(await handleSyncBatch(request,env,user));
      if (url.pathname === "/v1/catalogue-manifest") return respond(await handleCatalogueManifest(request,env,user,await readJson(request)));
      if (url.pathname === "/v1/catalogue-chunk") return respond(await handleCatalogueChunk(request,env,user,await readJson(request)));
      return respond(jsonResponse({error:"Route inconnue"},404));
    } catch (error) {
      console.error("Kovelyx Cloud request failed");
      if (/quota|daily limit|rate limit|too many requests|D1_ERROR:.*limit/i.test(String(error?.message || "")))
        return respond(jsonResponse({error:"Quota temporairement atteint ; modifications locales conservées"},429,{"retry-after":"900"}));
      return respond(jsonResponse({error:"Erreur du serveur Kovelyx"},500));
    }
  }
};
