import test from 'node:test';
import assert from 'node:assert/strict';
import worker from '../src/index.mjs';

test('discovery describes this server without database, account or secret',async()=>{
  const env={BETTER_AUTH_SECRET:'s'.repeat(40),KOVELYX_OWNER_USER_ID:'owner-id'};
  const response=await worker.fetch(new Request('https://comptes.example.org/.well-known/kovelyx'),env);
  assert.equal(response.status,200);
  const text=await response.text();
  assert.deepEqual(JSON.parse(text),{
    version:1,service:'kovelyx',self_hosted:true,backend_url:'https://comptes.example.org',
    publishable_key:'kovelyx-cloud',capabilities:{email_password_auth:true,tv_login:false}
  });
  assert.ok(!text.includes(env.BETTER_AUTH_SECRET)&&!text.includes('owner-id'));
});

test('discovery only answers GET on its exact path',async()=>{
  const env={BETTER_AUTH_SECRET:'s'.repeat(40)};
  for(const [path,method] of [['/.well-known/kovelyx','POST'],['/.well-known/other','GET']]) {
    const response=await worker.fetch(new Request('https://comptes.example.org'+path,{method}),env);
    assert.notEqual(response.status,200);
  }
});
