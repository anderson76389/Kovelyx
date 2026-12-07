import assert from "node:assert/strict";
import {test} from "node:test";
import {privateOwnerId,registrationsOpen,permitsAccount} from "../src/account-access.mjs";
test("owner mode is exact, private and closes registration even if bootstrap is open",()=>{
  const env={KOVELYX_OWNER_USER_ID:"owner-42",KOVELYX_REGISTRATION_OPEN:"true"};
  assert.equal(privateOwnerId(env),"owner-42");
  assert.equal(registrationsOpen(env),false);
  assert.equal(permitsAccount(env,"owner-42"),true);
  assert.equal(permitsAccount(env,"OWNER-42"),false);
  assert.equal(permitsAccount(env,"other"),false);
  assert.equal(permitsAccount(env,null),false);
});
test("existing recovery and explicit local bootstrap remain available without an owner binding",()=>{
  assert.equal(registrationsOpen({}),false);
  assert.equal(registrationsOpen({KOVELYX_REGISTRATION_OPEN:"true"}),true);
  assert.equal(permitsAccount({},"existing-id"),true);
  assert.equal(permitsAccount({},undefined),false);
  assert.throws(()=>privateOwnerId({KOVELYX_OWNER_USER_ID:"  "}));
  assert.throws(()=>permitsAccount({KOVELYX_OWNER_USER_ID:"invalid id"},"any"));
});
