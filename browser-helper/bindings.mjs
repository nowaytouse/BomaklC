// Keep the existing local keys authoritative, including on upgrades. Large mappings
// live in the extension's private database; an unreferenced record can never authorize.
const inlineLimit=4*1024*1024;

async function database(mode,operation) {
  const db=await new Promise((resolve,reject)=>{
    const open=indexedDB.open("bomaklc-bindings",1);
    open.onupgradeneeded=()=>open.result.createObjectStore("records");
    open.onerror=()=>reject(open.error);
    open.onsuccess=()=>resolve(open.result);
  });
  try {
    return await new Promise((resolve,reject)=>{
      const tx=db.transaction("records",mode);
      tx.onabort=()=>reject(tx.error??Error("本地存储操作已取消。"));
      const request=operation(tx.objectStore("records"));
      tx.oncomplete=()=>resolve(request.result);
    });
  } finally {db.close();}
}

export async function loadBinding(key){
  const value=(await chrome.storage.local.get(key))[key];
  if(!value?.bindingId)return value;
  const stored=await database("readonly",s=>s.get(value.bindingId));
  if(!stored || stored.key!==key)throw Error("找不到对应的本地记录，请重新核对原浏览器用户。");
  return stored.value;
}

async function discard(value){
  if(value?.bindingId)await database("readwrite",s=>s.delete(value.bindingId));
}

// Callers hold the same exclusive profile lock as bookmark mutations.
export async function saveBinding(key,value){
  const previous=(await chrome.storage.local.get(key))[key];
  // Avoid serializing the largest maps twice just to estimate size.
  const large=value.rows.length>12000 || new Blob([JSON.stringify(value)]).size>inlineLimit;
  const next=large?{bindingId:crypto.randomUUID()}:value;
  if(large)await database("readwrite",s=>s.add({key,value},next.bindingId));
  try {
    await chrome.storage.local.set({[key]:next});
  } catch(error){
    await discard(next);
    throw error;
  }
  // The new binding is already active. A failed cleanup must not imply a failed save.
  try {await discard(previous);} catch {return "old_record_retained";}
  return large?"database":"inline";
}

export async function forgetBindings(keys){
  const old=await chrome.storage.local.get(keys);
  await chrome.storage.local.remove(keys);
  for(const key of keys)await discard(old[key]);
}
