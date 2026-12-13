// Only the browser profile that issued these random occurrence references can resolve them.
const sig = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- BomaklC Chrome handoff v1 -->\n";
const braveSig = sig.replace("Chrome handoff", "Brave handoff");
export const requireThat = (ok, why) => { if (!ok) throw new Error(why); };
export async function sha(bytes) {
  const digest = await crypto.subtle.digest("SHA-256", typeof bytes === "string" ? new TextEncoder().encode(bytes) : bytes);
  return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2,"0")).join("");
}
const esc = s => String(s).replaceAll("&","&amp;").replaceAll('"',"&quot;").replaceAll("<","&lt;").replaceAll(">","&gt;").replaceAll("\r","&#13;").replaceAll("\n","&#10;");
export function indexTree(tree) {
  const map = new Map();
  function visit(node, parents) {
    if (typeof node.url === "string") {
      requireThat(!map.has(node.id), "浏览器返回了重复的书签标识。");
      map.set(node.id, {node, parents});
    } else {
      for (const child of node.children || []) visit(child, node.id === "0" ? parents : [...parents, node]);
    }
  }
  for (const root of tree) visit(root, []);
  return map;
}
const fingerprint = ({node:n,parents}) => sha(JSON.stringify([n.id,n.parentId,n.title,n.url,n.dateAdded,parents.map(p=>[p.id,p.title])]));
export const parentStamp = parents => sha(JSON.stringify(parents.map(p=>[p.id,p.title])));
const peerKey = n => JSON.stringify([n.parentId,n.title,n.url]);
export function peerIndex(records, excluded=new Set()) {
  const peers=new Map();
  for(const {node} of records) if(typeof node.url==="string" && !excluded.has(node.id)){
    const key=peerKey(node);if(!peers.has(key))peers.set(key,[]);peers.get(key).push(node.id);
  }
  return peers;
}
export const peerStamp=(peers,node)=>sha(JSON.stringify([...(peers.get(peerKey(node))||[])].sort()));
function localLeaf({node:n,parents}) {
  return n.syncing === false && Number.isSafeInteger(n.dateAdded) && !!n.url && !n.unmodifiable
    && parents.every(p=>!p.unmodifiable && p.syncing === false);
}
function render(tree, refs, backup, browser) {
  function line(n) {
    if (typeof n.url === "string") {
      if (!refs.has(n.id)) return "";
      const date = Number.isSafeInteger(n.dateAdded) ? ' ADD_DATE="' + Math.floor(n.dateAdded/1000) + '"' : "";
      const ref = (backup ? ' DATA-BOMAKLC-RESTORE="' : ' DATA-BOMAKLC-REF="') + refs.get(n.id) + '"';
      return '<DT><A HREF="' + esc(n.url) + '"' + date + ref + '>' + esc(n.title) + '</A>\n';
    }
    const children = (n.children || []).map(line).join("");
    if (n.id === "0" || (backup && !children)) return children;
    return "<DT><H3>" + esc(n.title) + "</H3>\n<DL><p>\n" + children + "</DL><p>\n";
  }
  const header = backup ? "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n" : browser==="Brave" ? braveSig : sig;
  return header + '<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n' + tree.map(line).join("") + "</DL><p>\n";
}
export async function capture(tree,browser="Chrome") {
  const byId=indexTree(tree), refs=new Map();
  requireThat(byId.size > 0, "这个配置没有可供审阅的书签。");
  const rows=[], pending=[];
  for(const [id,v] of byId){
    const ref=crypto.randomUUID(); refs.set(id,ref);
    pending.push(fingerprint(v).then(stamp=>({ref,id,stamp,local:localLeaf(v)})));
    if(pending.length===256){
      rows.push(...await Promise.all(pending));
      pending.length=0;
    }
  }
  rows.push(...await Promise.all(pending));
  const html=render(tree,refs,false,browser);
  return {html, session:{source:await sha(html), rows,browser}};
}
export function validatePlan(session, plan, exportHash, retainedRefs) {
  const migrated=plan?.schema==="bomaklc-migrated-cleanup-v1";
  requireThat(session && (migrated || plan?.schema==="bomaklc-source-cleanup-v1") && plan.source_sha256===session.source &&
    plan.export_sha256===exportHash, "清单、整理后的 HTML 与本浏览器配置的最近一次绑定不匹配。");
  requireThat(Array.isArray(plan.removed) && plan.removed.length>0, "没有手动标为移除的条目。");
  const marked=new Set(plan.removed), candidates=session.rows.filter(r=>marked.has(r.ref));
  requireThat(marked.size===plan.removed.length && candidates.length===marked.size, "清单含重复或不属于本次导入的标识。");
  const kept=migrated ? candidates : session.rows.filter(r=>!marked.has(r.ref));
  requireThat(kept.length===retainedRefs.length && kept.every((r,i)=>r.ref===retainedRefs[i]), "保留项与移除项不互补；不会删除任何原始收藏。");
  return candidates;
}
// This path is only for an interactive two-way App request. Never accept a
// set of URLs, an audit, or an identity from the exported HTML as a binding.
export async function nativeSource(tree) {
  const stamps=[],pending=[];
  for(const [id,{node:n,parents}] of indexTree(tree)){
    pending.push(nativeStamp(id,n,parents));
    if(pending.length===256) stamps.push(...await Promise.all(pending.splice(0)));
  }
  stamps.push(...await Promise.all(pending));
  return sha(stamps.join("\n"));
}
const nativeStamp=(id,n,parents)=>sha(JSON.stringify([id,n.parentId,n.title,n.url,Math.trunc(n.dateAdded),parents.map(p=>[p.id,p.title])]));
export async function nativeCandidates(tree, browser, plan, exportHash) {
  requireThat(plan.native_browser===browser && plan.export_sha256===exportHash &&
    ["bomaklc-native-migrated-v1","bomaklc-native-marked-v1"].includes(plan.schema) &&
    /^[a-f0-9]{64}$/.test(plan.app_commitment) && /^[a-f0-9]{64}$/.test(plan.recovery_sha256),
    "浏览器或导出副本不匹配。请切换到导入时的用户并核对副本。");
  requireThat(Array.isArray(plan.removed) && plan.removed.length>0, "清理范围为空。");
  const index=indexTree(tree), stamps=[], candidates=[], pending=[];
  const selected=new Set(plan.removed);
  async function flush(){
    for(const row of await Promise.all(pending)){
      stamps.push(row.ref);
      if(selected.has(row.ref)) candidates.push(row);
    }
    pending.length=0;
  }
  for(const [id,v] of index){
    const {node:n,parents}=v;
    pending.push((async()=>{
      const ref=await nativeStamp(id,n,parents);
      return {ref,id,stamp:await fingerprint(v),local:localLeaf(v)};
    })());
    if(pending.length===256) await flush();
  }
  await flush();
  requireThat(await sha(stamps.join("\n"))===plan.source_sha256,
    "不是导入时的用户，或书签、目录、顺序已变化。请先核对浏览器用户；如有改动，请回 App 重新导入。");
  requireThat(selected.size===plan.removed.length && candidates.length===selected.size &&
    candidates.every((r,i)=>r.ref===plan.removed[i]),"清单与原书签身份不符。");
  return candidates;
}
export async function validateLive(row, v) {
  requireThat(row.local && v && localLeaf(v), "一条书签已丢失、受托管、处于同步状态，或无法核实本地状态。");
  requireThat(await fingerprint(v)===row.stamp, "书签或所在文件夹在导入后有变动。请重新审阅。");
}
export async function preview(tree, candidates) {
  const current=indexTree(tree), refs=new Map(), entries=[], restore=[];
  const peers=peerIndex(current.values(),new Set(candidates.map(r=>r.id)));
  for (const row of candidates) {
    const v=current.get(row.id);
    await validateLive(row,v);
    refs.set(row.id,row.ref); entries.push({title:v.node.title,url:v.node.url,path:v.parents.map(p=>p.title)});
    restore.push({ref:row.ref,id:row.id,parentId:v.node.parentId,stamp:await parentStamp(v.parents),peers:await peerStamp(peers,v.node)});
  }
  return {entries,restore,backup:render(tree,refs,true)};
}
// No removeTree, title/URL lookup, direct disk edits or automatic retries.
export async function removeVerified(candidates, read, remove) {
  let done=0;
  try {
    for (const row of candidates) {
      await validateLive(row,await read(row.id));
      await remove(row.id);
      done++;
    }
  } catch(error) {
    throw new Error("浏览器已确认移除 " + done + "/" + candidates.length + " 条，操作已停止。请核对浏览器；若要恢复，请导入本次恢复 HTML。 " + error.message);
  }
  return done;
}
