/** Account identity is chosen only by the owner at deployment, never by a client. */
export function privateOwnerId(env) {
  const id=env.KOVELYX_OWNER_USER_ID;
  if(id===undefined || id===null || id==="")return null;
  if(typeof id!=="string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(id))
    throw new Error("Invalid private owner configuration");
  return id;
}
export function registrationsOpen(env) {
  return !privateOwnerId(env) && env.KOVELYX_REGISTRATION_OPEN==="true";
}
export function permitsAccount(env,userId) {
  if(typeof userId!=="string" || !userId)return false;
  const owner=privateOwnerId(env);
  return owner===null || userId===owner;
}
