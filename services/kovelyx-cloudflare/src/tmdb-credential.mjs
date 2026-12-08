import {jsonResponse,validProfileId} from "./contract.mjs";
import {privateOwnerId} from "./account-access.mjs";

// A separate, reserved row: never exported by normal sync or snapshot queries.
// The original TMDB key is encrypted at rest; only the authenticated owner of
// the exact profile may retrieve it. No third-party website can read this route.
const ITEM="private:tmdb-key:v1";
const enc=new TextEncoder(),dec=new TextDecoder();
const hex=bytes=>Array.from(new Uint8Array(bytes),b=>b.toString(16).padStart(2,"0")).join("");
function unhex(text) {
  if(typeof text!=="string"||! /^(?:[a-f0-9]{2})+$/.test(text))throw Error("Invalid encrypted credential");
  return Uint8Array.from(text.match(/../g),v=>parseInt(v,16));
}
async function encryptionKey(secret) {
  const material=await crypto.subtle.importKey("raw",enc.encode(secret),"HKDF",false,["deriveKey"]);
  return crypto.subtle.deriveKey({name:"HKDF",hash:"SHA-256",salt:enc.encode("Kovelyx credential vault v1"),
    info:enc.encode("TMDB profile credential")},material,{name:"AES-GCM",length:256},false,["encrypt","decrypt"]);
}
const aad=(owner,profile)=>enc.encode(JSON.stringify([ITEM,owner,profile]));
export async function handleTmdbCredential(request,env,user,url,readJson) {
  if(privateOwnerId(env)!==user.id)return jsonResponse({error:"Coffre réservé au propriétaire"},403);
  const origin=request.headers.get("origin");
  if(origin&&origin!==url.origin)return jsonResponse({error:"Origine interdite"},403);
  const profile=url.searchParams.get("profileId");
  if(!validProfileId(profile)||!await env.DB.prepare("SELECT id FROM kv_profiles WHERE id=? AND owner_id=?").bind(profile,user.id).first())
    return jsonResponse({error:"Profil introuvable"},404);
  if(request.method==="DELETE") {
    await env.DB.prepare("DELETE FROM kv_sync WHERE owner_id=? AND profile_id=? AND category='catalogues' AND item_key=?").bind(user.id,profile,ITEM).run();
    return jsonResponse({ok:true});
  }
  if(request.method==="GET") {
    const row=await env.DB.prepare("SELECT payload FROM kv_sync WHERE owner_id=? AND profile_id=? AND category='catalogues' AND item_key=? AND deleted=0").bind(user.id,profile,ITEM).first();
    if(!row)return jsonResponse({key:null});
    const {v,iv,cipher}=JSON.parse(row.payload);
    if(v!==1)throw Error("Unsupported credential version");
    const key=await encryptionKey(env.BETTER_AUTH_SECRET);
    const plain=await crypto.subtle.decrypt({name:"AES-GCM",iv:unhex(iv),additionalData:aad(user.id,profile)},key,unhex(cipher));
    const value=dec.decode(plain);
    if(!/^[a-f0-9]{32}$/i.test(value))throw Error("Invalid credential");
    return jsonResponse({key:value});
  }
  if(request.method!=="PUT")return jsonResponse({error:"Méthode interdite"},405);
  const body=await readJson(request);
  if(body?.consent!==true||typeof body.key!=="string"||! /^[a-f0-9]{32}$/i.test(body.key))
    return jsonResponse({error:"Clé TMDB v3 et consentement explicite requis"},400);
  const iv=crypto.getRandomValues(new Uint8Array(12)),key=await encryptionKey(env.BETTER_AUTH_SECRET);
  const cipher=await crypto.subtle.encrypt({name:"AES-GCM",iv,additionalData:aad(user.id,profile)},key,enc.encode(body.key));
  const payload=JSON.stringify({v:1,iv:hex(iv),cipher:hex(cipher)});
  await env.DB.prepare("INSERT INTO kv_sync (owner_id,profile_id,category,item_key,payload,revision,deleted,updated_at) VALUES (?,?,'catalogues',?,?,1,0,?) ON CONFLICT(owner_id,profile_id,category,item_key) DO UPDATE SET payload=excluded.payload,revision=kv_sync.revision+1,deleted=0,updated_at=excluded.updated_at").bind(user.id,profile,ITEM,payload,Date.now()).run();
  return jsonResponse({ok:true});
}
