import test from 'node:test';
import assert from 'node:assert/strict';
import {webcrypto} from 'node:crypto';
import {normalizeCatalogueAccess,sealCatalogueAccess,openCatalogueAccess,handleCatalogueAccess,CATALOGUE_ACCESS_ITEM} from '../src/catalogue-access.mjs';
import {validSyncInput} from '../src/contract.mjs';
if(!globalThis.crypto)globalThis.crypto=webcrypto;
const profile='123e4567-e89b-42d3-a456-426614174000', other='123e4567-e89b-42d3-a456-426614174001';
const secret='local-test-secret-not-production-123456789';
const values={tmdbKey:'a'.repeat(32),traktClientId:'b'.repeat(64)};
const input={profileId:profile,consent:true,revision:0,...values};
test('explicit consent and only catalogue credentials are accepted',()=>{
  assert.deepEqual(normalizeCatalogueAccess(input),values);
  for(const body of [{...input,consent:false},{...input,tmdbKey:'bad'},{...input,clientSecret:'x'},
      {...input,accessToken:'x'},{...input,tmdbKey:'',traktClientId:''},{...input,revision:-1}])
    assert.equal(normalizeCatalogueAccess(body),null);
  assert.equal(validSyncInput({profileId:profile,category:'profile_settings',itemKey:CATALOGUE_ACCESS_ITEM,revision:0,deleted:false,payload:{sealed:'fake'}}),false);
});
test('AES-GCM is randomized and bound to account and profile; no plaintext in envelopes',async()=>{
  const a=await sealCatalogueAccess(secret,'owner',profile,values),b=await sealCatalogueAccess(secret,'owner',profile,values);
  assert.notDeepEqual(a,b);assert(!JSON.stringify(a).includes(values.tmdbKey));assert(!JSON.stringify(a).includes(values.traktClientId));
  assert.deepEqual(await openCatalogueAccess(secret,'owner',profile,a),values);
  await assert.rejects(openCatalogueAccess(secret,'other-owner',profile,a));
  await assert.rejects(openCatalogueAccess(secret,'owner',other,a));
  await assert.rejects(openCatalogueAccess(secret+'x','owner',profile,a));
  const tampered={...a,sealed:(a.sealed[0]==='A'?'B':'A')+a.sealed.slice(1)};
  await assert.rejects(openCatalogueAccess(secret,'owner',profile,tampered));
});
test('profile ownership, revision conflict, revocation and no plaintext in D1',async()=>{
  let row=null;
  const DB={prepare(sql){return {bind(...args){return {
    async first(){if(sql.startsWith('SELECT id'))return args[0]===profile&&args[1]==='owner'?{id:profile}:null;
      assert.deepEqual(args,['owner',profile,CATALOGUE_ACCESS_ITEM]);return row;},
    async run(){if(sql.startsWith('INSERT')){assert.deepEqual(args.slice(0,3),['owner',profile,CATALOGUE_ACCESS_ITEM]);if(row)return {meta:{changes:0}};
      row={payload:args[3],revision:1,deleted:args[4]};}
      else {assert.deepEqual(args.slice(3,6),['owner',profile,CATALOGUE_ACCESS_ITEM]);if(row.revision!==args[6])return {meta:{changes:0}};
      row={payload:args[0],revision:row.revision+1,deleted:args[1]};}
      return {meta:{changes:1}};}
  };}};}};
  const env={DB,BETTER_AUTH_SECRET:secret};
  async function req(method,body,user='owner',id=profile){
    const url=new URL('https://example.test/v1/catalogue-access?profileId='+id);
    const request=new Request(url,{method,...(method==='GET'?{}:{body:JSON.stringify(body)})});
    return handleCatalogueAccess(request,env,{id:user},url,r=>r.json());
  }
  assert.equal((await req('GET',null,'other')).status,404);
  assert.equal((await req('GET',null,'owner',other)).status,404);
  assert.equal((await (await req('GET')).json()).present,false);
  assert.equal((await req('POST',{...input,consent:false})).status,400);
  assert.equal((await req('POST',input)).status,200);
  assert(!row.payload.includes(values.tmdbKey));assert(!row.payload.includes(values.traktClientId));
  const result=await (await req('GET')).json();assert.deepEqual(result,{schema:1,revision:1,present:true,...values});
  assert.equal((await req('POST',input)).status,409);
  assert.equal((await req('DELETE',{profileId:profile,revision:0})).status,409);
  assert.equal((await req('DELETE',{profileId:profile,revision:1})).status,200);
  assert.deepEqual(await (await req('GET')).json(),{schema:1,revision:2,present:false});
  assert.equal((await req('POST',{...input,revision:2,lockTmdb:true})).status,200);
  assert(!row.payload.includes(values.tmdbKey));
  assert.equal((await (await req('GET')).json()).tmdbLocked,true);
  const rotate={...input,revision:3,tmdbKey:'f'.repeat(32)};
  assert.equal((await req('POST',rotate)).status,409);
  assert.equal((await req('POST',{...rotate,lockTmdb:false})).status,400);
  assert.equal((await req('POST',{...rotate,lockTmdb:true},'other')).status,404);
  assert.equal((await req('POST',{...input,revision:3,traktClientId:''})).status,200);
  assert.equal((await (await req('GET')).json()).tmdbLocked,true);
  assert.equal((await req('POST',{...rotate,revision:4,lockTmdb:true})).status,200);
  assert.equal((await (await req('GET')).json()).tmdbKey,rotate.tmdbKey);
  assert.equal((await req('DELETE',{profileId:profile,revision:5})).status,200);
  assert.equal((await (await req('GET')).json()).present,false);
});
