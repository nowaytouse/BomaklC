import {capture, sha, validatePlan, preview, removeVerified, requireThat, parentStamp, peerIndex, peerStamp} from "./bookmarks.mjs";
const $=id=>document.getElementById(id);
let planFile,cleanFile,recovery,checked,restorePreview,working=false;
const status=s=>{$("status").textContent=s;};
function refresh(){
  $("backup").disabled=!checked || working;
  $("remove").disabled=working || !checked || !recovery || !$("external").checked || $("count").value!==String(checked.candidates.length);
  $("restore-apply").disabled=working || !restorePreview || !$("restore-external").checked || $("restore-count").value!==String(restorePreview.length);
}
function reset(){
  checked=recovery=restorePreview=null;
  $("restore-count").value="";$("restore-external").checked=false;
  $("items").replaceChildren(); $("count").value=""; $("external").checked=false; refresh();
}
function bind(id,fn){
  $(id).onclick=async()=>{
    if(working) return;
    working=true; refresh();
    try {await fn();} catch(e){status(e.name==="AbortError"?"已取消此步骤。":e.message);}
    finally {working=false;refresh();}
  };
}
async function openFile(extension,description){
  const types=[{description,accept:{[extension===".json"?"application/json":"text/html"]:[extension]}}];
  return (await window.showOpenFilePicker({multiple:false,types}))[0];
}
async function pickNew(name) {
  const handle=await window.showSaveFilePicker({suggestedName:name,types:[{description:"Bookmarks",accept:{"text/html":[".html"]}}]});
  requireThat((await handle.getFile()).size===0,"所选文件已有内容。请指定新的文件名。");
  return handle;
}
async function read(handle,max=128*1024*1024) {
  requireThat(handle,"请先选择所需文件。");
  const file=await handle.getFile();
  requireThat(file.size<=max,"文件太大；不会移除原始书签。");
  return file.arrayBuffer();
}
async function save(handle,text) {
  requireThat((await handle.getFile()).size===0,"目标已变更。请选择新文件。");
  const stream=await handle.createWritable(); await stream.write(text); await stream.close();
  requireThat(await sha(await read(handle))===await sha(text),"文件写入后未通过回读校验。");
}
function chromeOnly() {
  requireThat(navigator.userAgentData?.brands.some(v=>v.brand==="Google Chrome" && Number(v.version)>=134)
    && !chrome.extension.inIncognitoContext,"仅支持 Google Chrome 134 或更新版本的普通窗口。");
}
async function exclusive(fn){
  return navigator.locks.request("bomaklc-original-bookmarks",{ifAvailable:true}, async lock=>{
    requireThat(lock,"另一个助手页面正在操作，请稍后再试。");return fn();
  });
}
async function syncGate() {
  requireThat(await chrome.permissions.contains({permissions:["management"]}),"需要一次扩展管理读取权限以排除其他书签扩展；否则不允许删除。");
  const extensions=await chrome.management.getAll();
  const other=extensions.find(e=>e.id!==chrome.runtime.id && e.enabled && (e.type==="extension"||e.type==="legacy_packaged_app")
    && (!Array.isArray(e.permissions) || e.permissions.includes("bookmarks") || e.permissions.includes("debugger")));
  requireThat(!other,"无法排除其他启用的扩展在读取或同步书签："+(other?.name||""));
}
async function verify() {
  chromeOnly(); await syncGate();
  const {session}=await chrome.storage.local.get("session");
  const plan=JSON.parse(new TextDecoder().decode(await read(planFile,8*1024*1024)));
  const bytes=await read(cleanFile), exportHash=await sha(bytes);
  requireThat(session && exportHash===plan.export_sha256 && session.source===plan.source_sha256,"文件已变化、配置不匹配或绑定已过期。");
  const html=new DOMParser().parseFromString(new TextDecoder("utf-8",{fatal:true}).decode(bytes),"text/html");
  const refs=[...html.querySelectorAll("a[href]")].map(a=>a.getAttribute("data-bomaklc-ref"));
  const candidates=validatePlan(session,plan,exportHash,refs);
  return {source:session.source,exportHash,candidates,...await preview(await chrome.bookmarks.getTree(),candidates)};
}
bind("capture",async()=>{
  chromeOnly();
  const handle=await pickNew("BomaklC-绑定收藏.html");
  await exclusive(async()=>{
    const {html,session}=await capture(await chrome.bookmarks.getTree());
    await save(handle,html);await chrome.storage.local.set({session});
  });
  reset(); status("已保存绑定 HTML。请在 BomaklC 打开此文件开始审阅；没有删除书签。");
});
bind("plan",async()=>{const f=await openFile(".json","BomaklC 清理清单");reset();planFile=f;$("plan-name").textContent=f.name;status("已选择清理清单。");});
bind("clean",async()=>{const f=await openFile(".html","整理后的 HTML");reset();cleanFile=f;$("clean-name").textContent=f.name;status("已选择整理后的 HTML。");});
bind("check",async()=>{
  reset();chromeOnly();
  requireThat(planFile && cleanFile,"请先选择清理清单和整理后的 HTML。");
  requireThat(await chrome.permissions.request({permissions:["management"]}),"未获准核对其他扩展；不会移除书签。");
  checked=await verify();
  for(const e of checked.entries){const li=document.createElement("li");li.textContent=e.path.join(" / ")+"　›　"+e.title+"　"+e.url;$("items").append(li);}
  status("待从当前配置移除 "+checked.candidates.length+" 条。请检查明细，另存恢复文件。");
});
bind("backup",async()=>{
  const handle=await pickNew("BomaklC-原始收藏恢复.html");
  await save(handle,checked.backup); recovery=handle;status("恢复文件已回读核实："+handle.name+"。原始书签尚未变更。");
});
async function readLive(id) {
  const [node]=await chrome.bookmarks.get(id);
  requireThat(node && typeof node.url==="string","对象不是书签。");
  const parents=[], seen=new Set([id]); let parent=node.parentId;
  while(parent!=="0"){
    requireThat(parent && !seen.has(parent),"无法核对父文件夹。");
    seen.add(parent); const [p]=await chrome.bookmarks.get(parent); requireThat(p && !p.url,"父文件夹失效。");
    parents.unshift(p);parent=p.parentId;
  }
  return {node,parents};
}
bind("remove",async()=>{
  requireThat(checked && recovery && $("external").checked && $("count").value===String(checked.candidates.length),"请先核对条数与外部同步状态。");
  const original=checked, backupFile=recovery;
  try {
    await exclusive(async()=>{
      const fresh=await verify();
      requireThat(fresh.source===original.source && fresh.exportHash===original.exportHash
        && JSON.stringify(fresh.candidates)===JSON.stringify(original.candidates) && fresh.backup===original.backup,"预览已过期，需要重新核对。");
      requireThat(await sha(await read(backupFile))===await sha(fresh.backup),"恢复文件已变化，未删除任何原始项。");
      // Invalidate before the first mutation. A crash or a second tab cannot replay the plan.
      await chrome.storage.local.remove(["session","undo"]);
      let changed=false;
      const change=()=>{changed=true;};
      const watch=[chrome.bookmarks.onChanged,chrome.bookmarks.onMoved,chrome.bookmarks.onImportBegan];
      for(const event of watch) event.addListener(change);
      let done;
      try {
        done=await removeVerified(fresh.candidates,async id=>{await syncGate();return readLive(id);},id=>{
          requireThat(!changed,"检测到并发书签修改，剩余操作已取消。");
          return chrome.bookmarks.remove(id);
        });
      } finally {for(const event of watch) event.removeListener(change);}
      try {
        // Retain only the matching backup digest, original IDs and parent fingerprints.
        await chrome.storage.local.set({undo:{digest:await sha(fresh.backup),rows:fresh.restore}});
      } catch {
        status("已移除 "+done+" 条，未能保存一键撤销凭据。仍可手动导入已核实的恢复 HTML："+backupFile.name);return;
      }
      status("已移除 "+done+" 条。如需撤销，在下方选择恢复文件 "+backupFile.name+"；也可以在 Chrome 中手动导入。不会自动重试。");
    });
  } finally {reset();}
});
$("external").onchange=$("count").oninput=refresh;

async function restoreItems(handle) {
  await syncGate();
  const {undo}=await chrome.storage.local.get("undo"), bytes=await read(handle);
  requireThat(undo?.rows.length && await sha(bytes)===undo.digest,"恢复文件不是本配置最近一次完整移除的备份。");
  const doc=new DOMParser().parseFromString(new TextDecoder().decode(bytes),"text/html");
  const anchors=[...doc.querySelectorAll("a[href][data-bomaklc-restore]")];
  const links=new Map(anchors.map(a=>[a.dataset.bomaklcRestore,{title:a.textContent,url:a.getAttribute("href")}]));
  requireThat(links.size===undo.rows.length,"恢复文件的条目不完整。");
  const actual=new Map();
  function walk(n,path) {actual.set(n.id,{node:n,path});for(const child of n.children||[]) walk(child,n.id==="0"?path:[...path,n]);}
  for(const r of await chrome.bookmarks.getTree()) walk(r,[]);
  const peers=peerIndex(actual.values());
  const rows=[];
  for(const r of undo.rows){
    const parent=actual.get(r.parentId), link=links.get(r.ref);
    requireThat(link && !actual.has(r.id) && parent && !parent.node.url,"原始书签仍在，或找不到原文件夹；不会重复创建。");
    const trail=[...parent.path,parent.node];
    requireThat(trail.every(n=>n.syncing===false && !n.unmodifiable) && await parentStamp(trail)===r.stamp,"原文件夹有变动、被托管或不再是本地文件夹。");
    requireThat(await peerStamp(peers,{parentId:r.parentId,...link})===r.peers,"同名同址的条目已变化或可能已恢复；请先手动核对。");
    rows.push({parentId:r.parentId,...link});
  }
  return rows;
}
bind("restore",async()=>{
  chromeOnly();reset();
  const file=await openFile(".html","上次原始收藏恢复文件");
  const rows=await restoreItems(file);restorePreview={file,length:rows.length};
  for(const r of rows){const li=document.createElement("li");li.textContent=r.title+"　"+r.url;$("items").append(li);}
  status("拟恢复 "+rows.length+" 条至原文件夹。请核实没有通过其他方式恢复，再输入数量确认。");
});
bind("restore-apply",async()=>{
  const state=restorePreview;
  requireThat(state && $("restore-external").checked && $("restore-count").value===String(state.length),"尚未确认恢复。");
  let done=0,changed=false;
  try {
    await exclusive(async()=>{
      const rows=await restoreItems(state.file);
      requireThat(rows.length===state.length,"预览已过期。");
      await chrome.storage.local.remove("undo");
      const change=()=>{changed=true;},watch=[chrome.bookmarks.onChanged,chrome.bookmarks.onMoved,chrome.bookmarks.onRemoved,chrome.bookmarks.onImportBegan];
      for(const event of watch) event.addListener(change);
      try {
        for(const row of rows) {
          await syncGate();
          const [parent]=await chrome.bookmarks.get(row.parentId);
          requireThat(!changed && parent && !parent.url && parent.syncing===false && !parent.unmodifiable,"恢复过程中原文件夹发生变化。");
          await chrome.bookmarks.create(row);done++;
        }
      } finally {for(const event of watch) event.removeListener(change);}
      status("已将 "+done+" 条收藏恢复到原文件夹。");
    });
  } catch(e){throw new Error("已确认恢复 "+done+"/"+state.length+" 条。请核对浏览器，不会自动重试。 "+e.message);}
  finally{reset();}
});
$("restore-external").onchange=$("restore-count").oninput=refresh;
