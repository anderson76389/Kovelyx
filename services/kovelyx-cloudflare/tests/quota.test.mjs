import test from 'node:test';
import assert from 'node:assert/strict';
import worker from '../src/index.mjs';

const request=(path,method='GET')=>new Request('https://worker.example'+path,{
  method,headers:{'CF-Connecting-IP':'192.0.2.1',Origin:'https://anderson76389.github.io'}
});

test('Budget distinct avant D1, sans bloquer les profils et les transferts',async()=>{
  const keys=[];
  const env={PUBLIC_PROBE_LIMIT:{async limit({key}){keys.push(key);return {success:false}}}};
  for(const req of [request('/ready'),request('/api/auth/sign-in/email','POST')]){
    const response=await worker.fetch(req,env);
    assert.equal(response.status,429);
    assert.equal(response.headers.get('retry-after'),'60');
    assert.equal(response.headers.get('cache-control'),'no-store');
    assert.equal(response.headers.get('access-control-allow-origin'),'https://anderson76389.github.io');
  }
  for(const path of ['/v1/profiles','/v1/sync','/v1/catalogue-chunk','/v1/profile-media'])
    assert.equal((await worker.fetch(request(path),env)).status,503); // D1 absent
  assert.equal((await worker.fetch(request('/ready','OPTIONS'),env)).status,204);
  assert.deepEqual(keys,['ready:192.0.2.1','login:192.0.2.1']);
});

test('Un parcours du schéma et une vérification privée, sans cache des droits',async()=>{
  let reads=0,exists=true;
  const results=['user','session','account','kv_profiles','kv_profile_media_uploads',
    'kv_profile_media_upload_chunks','kv_profile_pins','idx_kv_sync_cursor'].map(name=>({name}));
  results.push({name:'kv_sync',sql:"'watched_items' sync_seq"},{name:'kv_profile_media',sql:'18000000'},
    {name:'kv_profile_media_chunks',sql:'0 AND 34'});
  const env={BETTER_AUTH_SECRET:'x'.repeat(32),KOVELYX_OWNER_USER_ID:'owner',
    DB:{prepare(){reads++;return {all:async()=>({results}),bind:()=>({first:async()=>exists})}}}};
  assert.equal((await worker.fetch(request('/ready'),env)).status,200);
  assert.equal(reads,2);
  exists=false;
  assert.equal((await worker.fetch(request('/ready'),env)).status,503);
});
