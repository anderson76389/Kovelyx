import {jsonResponse,validProfileId} from './contract.mjs';

/** Explicitly opted-in, profile-scoped catalog access. Never share debrid,
 * OAuth access/refresh tokens, or OAuth client secrets. The ordinary sync
 * endpoint carries only the encrypted envelope and its revision. */
export const CATALOGUE_ACCESS_ITEM = 'catalogue_access_v1';
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8',{fatal:true});
const hex32=/^[a-f0-9]{32}$/i;
const hex64=/^[a-f0-9]{64}$/i;
const fields=new Set(['profileId','consent','tmdbKey','traktClientId','revision','lockTmdb']);
function b64(bytes){return btoa(String.fromCharCode(...new Uint8Array(bytes)));}
function unb64(value){return Uint8Array.from(atob(value),c=>c.charCodeAt(0));}
function context(owner,profile){return encoder.encode(JSON.stringify(['kovelyx-catalogue-access-v1',owner,profile]));}
export function normalizeCatalogueAccess(body){
  if(!body||typeof body!=='object'||Array.isArray(body)||Object.keys(body).some(k=>!fields.has(k))||
     body.consent!==true||!validProfileId(body.profileId)||!Number.isSafeInteger(body.revision)||body.revision<0)return null;
  const tmdbKey=typeof body.tmdbKey==='string'?body.tmdbKey.trim():'';
  const traktClientId=typeof body.traktClientId==='string'?body.traktClientId.trim():'';
  if((tmdbKey&&!hex32.test(tmdbKey))||(traktClientId&&!hex64.test(traktClientId))||(!tmdbKey&&!traktClientId))return null;
  if ('lockTmdb' in body && (body.lockTmdb!==true || !tmdbKey)) return null;
  return body.lockTmdb ? {tmdbKey,traktClientId,tmdbLocked:true} : {tmdbKey,traktClientId};
}
async function keyFor(secret,owner,profile){
  if(typeof secret!=='string'||secret.length<32)throw Error('catalogue access encryption unavailable');
  const material=await crypto.subtle.importKey('raw',encoder.encode(secret),'HKDF',false,['deriveKey']);
  return crypto.subtle.deriveKey({name:'HKDF',hash:'SHA-256',salt:await crypto.subtle.digest('SHA-256',context(owner,profile)),
    info:encoder.encode('Kovelyx catalogues / AES-GCM / v1')},material,{name:'AES-GCM',length:256},false,['encrypt','decrypt']);
}
export async function sealCatalogueAccess(secret,owner,profile,values){
  const key=await keyFor(secret,owner,profile);
  const nonce=crypto.getRandomValues(new Uint8Array(12));
  const encrypted=await crypto.subtle.encrypt({name:'AES-GCM',iv:nonce,additionalData:context(owner,profile),tagLength:128},key,
    encoder.encode(JSON.stringify(values)));
  return {schema:1,nonce:b64(nonce),sealed:b64(encrypted)};
}
export async function openCatalogueAccess(secret,owner,profile,envelope){
  if(envelope?.schema!==1||typeof envelope.nonce!=='string'||typeof envelope.sealed!=='string'||
     envelope.nonce.length!==16||envelope.sealed.length>1024)throw Error('invalid catalogue envelope');
  const key=await keyFor(secret,owner,profile);
  const bytes=await crypto.subtle.decrypt({name:'AES-GCM',iv:unb64(envelope.nonce),
    additionalData:context(owner,profile),tagLength:128},key,unb64(envelope.sealed));
  const values=JSON.parse(decoder.decode(bytes));
  if(!values||Object.keys(values).length!==(values.tmdbLocked===true?3:2) ||
     ('tmdbLocked' in values && (values.tmdbLocked!==true || !values.tmdbKey))||typeof values.tmdbKey!=='string'||typeof values.traktClientId!=='string'||
     (!values.tmdbKey&&!values.traktClientId)||(values.tmdbKey&&!hex32.test(values.tmdbKey))||
     (values.traktClientId&&!hex64.test(values.traktClientId)))throw Error('invalid catalogue values');
  return values;
}
export async function handleCatalogueAccess(request,env,user,url,readJson){
  // The caller has already checked the authenticated account and owner-only
  // policy. Check the actual profile again for every read and write.
  if(!['GET','POST','DELETE'].includes(request.method))return jsonResponse({error:'Méthode interdite'},405);
  const body=request.method==='GET'?null:await readJson(request);
  const profile=request.method==='GET'?url.searchParams.get('profileId'):body?.profileId;
  if(!validProfileId(profile))return jsonResponse({error:'Profil invalide'},400);
  const owner=user.id;
  const owned=await env.DB.prepare('SELECT id FROM kv_profiles WHERE id=? AND owner_id=?').bind(profile,owner).first();
  if(!owned)return jsonResponse({error:'Profil introuvable'},404);
  const row=await env.DB.prepare("SELECT payload,revision,deleted FROM kv_sync WHERE owner_id=? AND profile_id=? AND category='profile_settings' AND item_key=?")
    .bind(owner,profile,CATALOGUE_ACCESS_ITEM).first();
  const revision=Number(row?.revision||0);
  if(request.method==='GET'){
    if(!row||row.deleted===1)return jsonResponse({schema:1,revision,present:false});
    if(url.searchParams.get('status')==='1')return jsonResponse({schema:1,revision,present:true});
    try{
      const values=await openCatalogueAccess(env.BETTER_AUTH_SECRET,owner,profile,JSON.parse(row.payload));
      return jsonResponse({schema:1,revision,present:true,...values});
    }catch{return jsonResponse({error:'Accès catalogue à reconfigurer sur l’appareil propriétaire'},409);}
  }
  if(!Number.isSafeInteger(body?.revision)||body.revision<0)return jsonResponse({error:'Révision invalide'},400);
  if(body.revision!==revision)return jsonResponse({error:'Configuration modifiée sur un autre appareil'},409);
  const deleted=request.method==='DELETE';
  if(deleted&&Object.keys(body).some(k=>!['profileId','revision'].includes(k)))return jsonResponse({error:'Données invalides'},400);
  const values=deleted?null:normalizeCatalogueAccess(body);
  if(!deleted&&!values)return jsonResponse({error:'Consentement et identifiants de catalogue valides requis'},400);
  // A normal device sync must never rotate a pinned key, even if a stale
  // client knows the current revision. Explicit revocation stays available.
  if (!deleted && row && row.deleted!==1) {
    let previous;
    try {
      previous=await openCatalogueAccess(env.BETTER_AUTH_SECRET,owner,profile,JSON.parse(row.payload));
    } catch { return jsonResponse({error:'Révoquez l’accès illisible avant de le remplacer'},409); }
    if (previous.tmdbLocked) {
      if (values.tmdbKey!==previous.tmdbKey && !body.lockTmdb)
        return jsonResponse({error:'Clé TMDB verrouillée pour ce profil'},409);
      values.tmdbLocked=true;
    }
  }
  if(deleted&&(!row||row.deleted===1))return jsonResponse({schema:1,revision,present:false});
  const payload=JSON.stringify(deleted?{schema:1,removed:true}:await sealCatalogueAccess(env.BETTER_AUTH_SECRET,owner,profile,values));
  const now=Date.now();
  const result=revision===0
    ?await env.DB.prepare("INSERT OR IGNORE INTO kv_sync (owner_id,profile_id,category,item_key,payload,revision,deleted,updated_at) VALUES (?,?,'profile_settings',?,?,1,?,?)")
      .bind(owner,profile,CATALOGUE_ACCESS_ITEM,payload,deleted?1:0,now).run()
    :await env.DB.prepare("UPDATE kv_sync SET payload=?,revision=revision+1,deleted=?,updated_at=? WHERE owner_id=? AND profile_id=? AND category='profile_settings' AND item_key=? AND revision=?")
      .bind(payload,deleted?1:0,now,owner,profile,CATALOGUE_ACCESS_ITEM,revision).run();
  // Le curseur de la migration 0006 ajoute une écriture via un trigger D1.
  // La clé primaire et la révision limitent la requête directe à une seule ligne.
  if(!(Number(result.meta?.changes)>0))return jsonResponse({error:'Configuration modifiée sur un autre appareil'},409);
  return jsonResponse({schema:1,revision:revision+1,present:!deleted,...(values?.tmdbLocked ? {tmdbLocked:true} : {})});
}
