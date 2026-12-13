import {capture, sha, validatePlan, nativeSource, nativeCandidates, preview, removeVerified, requireThat, parentStamp, peerIndex, peerStamp} from "./bookmarks.mjs";
import {loadBinding,saveBinding,forgetBindings} from "./bindings.mjs";
const $=id=>document.getElementById(id);
// Internal event codes and numbers only. No exception messages or user input.
const events=[];
function record(step,result,size,limit){
  const line=[new Date().toISOString(),step,result];
  if(Number.isSafeInteger(size))line.push("bytes="+size);
  if(Number.isSafeInteger(limit))line.push("limit="+limit);
  events.push(line.join(" "));
  if(events.length>80)events.shift();
  const view=$("log-view");
  view.value=events.join("\n");
  view.scrollTop=view.scrollHeight;
}
$("clear-log").onclick=()=>{events.length=0;$("log-view").value="";};
$("save-log").onclick=()=>download("BomaklC-helper.log",events.join("\n")+"\n");
record("helper",globalThis.chrome?.runtime?.getManifest?.().version??"test");
let planFile,cleanFile,recovery,checked,restorePreview,channel,working=false;
const status=(s,error=false)=>{$("status").classList.toggle("error",error);$("status").textContent=s;};
function show(step) {
  for(const id of ["start","connect","preview","waiting","verify-save"]) $(id).hidden=id!==step;
  $("back").hidden=["start","waiting","verify-save"].includes(step);
  const heading=$(step).querySelector("h1");
  heading.tabIndex=-1;heading.focus();
}
function start(){
  channel?.close?.();
  $("cancel-direct").hidden=true;
  reset();channel=planFile=cleanFile=null;
  $("check").hidden=$("reason").hidden=true;
  $("clean-name").textContent="";
  show("start");
}
function backupVerified(){
  return !!checked && (channel?.direct ? channel.connected && !!checked.recoveryHash : channel?.manual ? !!checked.recoveryHash : !!recovery);
}
function refresh(){
  for(const id of ["direct","capture","pair","plan","clean","check","back","restore"]) $(id).disabled=working;
  $("backup").disabled=!checked || working;
  $("remove").disabled=working || !backupVerified() || !$("external").checked || (checked.migrated && !$("imported").checked) || $("count").value!==String(checked.candidates.length);
  $("restore-apply").disabled=working || !restorePreview || !$("restore-external").checked || $("restore-count").value!==String(restorePreview.length);
}
function reset(){
  checked=recovery=restorePreview=null;
  $("approval").hidden=true;
  $("backup-note").textContent="";
  $("scope").textContent=""; $("transfer").hidden=true;$("imported").checked=false;
  $("restore-count").value="";$("restore-external").checked=false;
  $("items").replaceChildren(); $("count").value=""; $("external").checked=false; refresh();
}
function bind(id,fn){
  $(id).onclick=async()=>{
    if(working || $(id).disabled) return;
    working=true; refresh();
    record(id,"start");
    try {await fn();record(id,"end");} catch(e){
      const cancelled=e.name==="AbortError";
      record(id,cancelled?"cancelled":"failed");
      status(cancelled?"已取消此步骤。":e.message,!cancelled);
    }
    finally {working=false;refresh();}
  };
}
bind("back",async()=>{start();status("");});
// A file input grants read access only. Never treat it as a writable directory.
function selectFile(accept) {
  return new Promise((resolve,reject)=>{
    const input=document.createElement("input");
    input.type="file";input.accept=accept;
    input.oncancel=()=>reject(new DOMException("Cancelled","AbortError"));
    input.onchange=()=>{
      const file=input.files[0];
      if(!file)return input.oncancel();
      resolve({name:file.name,getFile:async()=>file});
    };
    input.click();
  });
}
function download(name,text) {
  const link=document.createElement("a");
  link.download=name;
  const type=name.endsWith(".json")?"application/json":name.endsWith(".log")?"text/plain":"text/html;charset=utf-8";
  link.href=URL.createObjectURL(new Blob([text],{type}));
  try {link.click();} finally {setTimeout(()=>URL.revokeObjectURL(link.href),60000);}
}
// The permission to read a download must come from a second, explicit user gesture.
async function receiveFile(button,cancel,accept,expires) {
  let timer;
  try {
    return await new Promise((resolve,reject)=>{
      $(cancel).onclick=()=>reject(new DOMException("Cancelled","AbortError"));
      $(button).onclick=async()=>{
        $(button).disabled=true;
        try {resolve(await selectFile(accept));}
        catch(e){
          if(e.name!=="AbortError") return reject(e);
          $(button).disabled=false;
        }
      };
      if(expires) timer=setTimeout(()=>reject(Error("授权已过期，没有移除书签。")),Math.max(0,expires-Date.now()));
    });
  } finally {
    clearTimeout(timer);
    $(button).onclick=$(cancel).onclick=null;
    $(button).disabled=false;
  }
}
async function openFile(extension,description){
  if(typeof window.showOpenFilePicker!=="function") return selectFile(extension);
  const types=[{description,accept:{[extension===".json"?"application/json":"text/html"]:[extension]}}];
  return (await window.showOpenFilePicker({multiple:false,types}))[0];
}
async function pickNew(name) {
  if(typeof window.showSaveFilePicker!=="function") return {downloadName:name};
  const handle=await window.showSaveFilePicker({suggestedName:name,types:[{description:"Bookmarks",accept:{"text/html":[".html"]}}]});
  requireThat((await handle.getFile()).size===0,"所选文件已有内容。请指定新的文件名。");
  return handle;
}
const MiB=1024*1024;
const fileTypes={
  plan:["所选 JSON 文件",128*MiB],
  html:["书签 HTML",256*MiB],
  export:["导出副本 HTML",256*MiB],
  recovery:["恢复文件 HTML",256*MiB],
  marker:["确认文件 confirm.json",2048],
};
const planGuide="请在 App 导出后点「定位清理清单」，选择高亮的 plan.json。旧导出请在 App 首页点「恢复上次审阅」。";
function rejectOtherFile(file,header) {
  function reject(code,why){
    record("plan",code,file.size);
    throw Error(why+planGuide);
  }
  // Check a small prefix first, even for renamed or oversized reports.
  if(/"schema_version"\s*:\s*"bookmark-review-audit-v\d+"/.test(header) ||
      /\.review-audit(?: \(\d+\))?\.json$/i.test(file.name)){
    reject("review_audit","这是导出审计报告，只记录整理结果，不能授权移除。");
  }
  if(/^probe-plan\.json$/i.test(file.name) || /"(?:content_requires_live_site|content_skips_confirmed_dead_sites)"\s*:/.test(header)){
    reject("probe_plan","这是网址检测计划，不是清理清单。");
  }
  if(/"roots"\s*:\s*\{/.test(header))reject("browser_data","这是浏览器原始书签数据，不能作为清理清单。");
  if(header.startsWith("<") || /\.html?$/i.test(file.name))reject("wrong_type","选中的是 HTML。");
}
async function read(handle,kind="html") {
  requireThat(handle,"请先选择所需文件。");
  const [label,max]=fileTypes[kind];
  let file,header;
  try {
    file=await handle.getFile();
    if(kind==="plan")header=(await file.slice(0,4096).text()).trimStart();
  } catch {
    record(kind,"open_failed");
    throw Error("无法打开"+label+"。请确认文件仍在本机且允许读取，再重新选择。");
  }
  if(kind==="plan")rejectOtherFile(file,header);
  if(file.size>max){
    record(kind,"too_large",file.size,max);
    const unit=max>=MiB?MiB:1024, suffix=max>=MiB?" MiB":" KiB";
    const hint=kind==="plan"?planGuide:kind==="marker"?"请选择本次 confirm.json。":"请核对所选文件，勿截断或手动修改。";
    throw Error(label+" 为 "+(Math.ceil(file.size/unit*100)/100)+suffix+"，上限 "+max/unit+suffix+"。"+hint);
  }
  try {
    const bytes=await file.arrayBuffer();
    requireThat(bytes.byteLength===file.size,"Incomplete read");
    record(kind,"read",file.size,max);
    return bytes;
  } catch {
    record(kind,"read_failed",file.size,max);
    throw Error(label+" 未能完整读取。请确认文件未被移动或改写，再重新选择。");
  }
}
async function readPlan(handle){
  const raw=await read(handle,"plan");
  try {
    const plan=JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(raw));
    if(!["bomaklc-source-cleanup-v1","bomaklc-migrated-cleanup-v1","bomaklc-native-marked-v1","bomaklc-native-migrated-v1"].includes(plan?.schema))throw Error();
    return {raw,plan};
  } catch {
    record("plan","invalid_format",raw.byteLength);
    throw Error("这不是可用的清理清单。"+planGuide);
  }
}
async function save(handle,text,kind="html") {
  const size=new Blob([text]).size;
  if(size>fileTypes[kind][1]){
    record(kind,"too_large",size,fileTypes[kind][1]);
    throw Error(fileTypes[kind][0]+" 为 "+size+" 字节，超出可回读上限 "+fileTypes[kind][1]+" 字节。未保存。");
  }
  if(handle.downloadName){
    download(handle.downloadName,text);
    $("save-note").textContent="浏览器不支持直接保存。请重新选择 "+handle.downloadName+"，核对通过后才能继续。";
    status("");show("verify-save");
    try {
      const saved=await receiveFile("read-back","cancel-save",".html");
      requireThat(await sha(await read(saved,kind))===await sha(text),"文件内容不匹配。请重新保存并选择刚下载的文件。");
      return saved;
    } finally {show(checked?"preview":"start");}
  }
  requireThat((await handle.getFile()).size===0,"目标已变更。请选择新文件。");
  const stream=await handle.createWritable(); await stream.write(text); await stream.close();
  requireThat(await sha(await read(handle,kind))===await sha(text),"文件写入后未通过回读校验。");
  return handle;
}
async function currentBrowser() {
  const brands=navigator.userAgentData?.brands??[];
  const brave=brands.some(v=>v.brand==="Brave") || await navigator.brave?.isBrave?.();
  requireThat(brands.some(v=>v.brand==="Chromium" && Number(v.version)>=134)
    && (brave || brands.some(v=>v.brand==="Google Chrome"))
    && !chrome.extension.inIncognitoContext,"仅支持 Chromium 134 或更新版本的 Brave、Chrome 普通窗口。");
  return brave?"Brave":"Chrome";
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
  const browser=await currentBrowser(); await syncGate();
  const {raw,plan}=channel?.direct ? channel : await readPlan(planFile);
  const native=plan.schema.startsWith("bomaklc-native-");
  const migrated=plan.schema==="bomaklc-migrated-cleanup-v1" || plan.schema==="bomaklc-native-migrated-v1";
  requireThat(!(native || migrated) || channel,"此清单必须通过「连接 App」打开。");
  requireThat(channel ? /^[a-f0-9]{64}$/.test(plan.app_commitment) : !("app_commitment" in plan),"清单与请求模式不匹配。");
  const bytes=channel?.direct ? null : await read(cleanFile,"export");
  const exportHash=channel?.direct ? channel.exportHash : await sha(bytes);
  requireThat(!channel?.direct || (channel.connected && native),"本机连接已关闭或来源不匹配。");
  const tree=await chrome.bookmarks.getTree();
  let candidates;
  if(native){
    candidates=await nativeCandidates(tree,browser,plan,exportHash);
  }else{
    const session=await loadBinding("session");
    requireThat((session?.browser??"Chrome")===browser,"原浏览器不匹配。");
    requireThat(session && exportHash===plan.export_sha256 && session.source===plan.source_sha256,"文件已变化、配置不匹配或绑定已过期。");
    const html=new DOMParser().parseFromString(new TextDecoder("utf-8",{fatal:true}).decode(bytes),"text/html");
    const refs=[...html.querySelectorAll("a[href]")].map(a=>a.getAttribute("data-bomaklc-ref"));
    candidates=validatePlan(session,plan,exportHash,refs);
  }
  const live=await preview(tree,candidates);
  const recoveryHash=await sha(live.backup);
  if(channel?.manual || plan.recovery_sha256!==undefined){
    requireThat(plan.recovery_sha256===recoveryHash,"恢复文件指纹与当前书签不一致。未移除，请回 App 重新核对。");
  }
  return {source:plan.source_sha256,exportHash,candidates,migrated,commitment:plan.app_commitment,digest:await sha(raw),browser,recoveryHash,...live};
}
bind("capture",async()=>{
  const browser=await currentBrowser();
  const handle=await pickNew("BomaklC-绑定收藏.html");
  await exclusive(async()=>{
    const {html,session}=await capture(await chrome.bookmarks.getTree(),browser);
    await save(handle,html);
    try {record("binding",await saveBinding("session",session));}
    catch {
      record("binding","write_failed");
      throw Error("HTML 已保存，但浏览器未能保存对应的本地记录。请检查可用存储空间，重新保存后再导入。");
    }
  });
  start();$("capture-hint").textContent="重新保存会使上一次的连接失效";
  status("已保存绑定 HTML。回到 App 单独导入这份文件。整理并导出后，再回来点「连接 App」。");
});
// One request at a time, with bounded responses. A disconnect never opens
// a picker or silently retries a destructive operation on a second channel.
function openLink(){
  const notFound="未连上 App。请在 BomaklC 的「迁移与原件清理」点击「连接浏览器」，确认使用的是 App 随附的扩展，再重试。";
  let port;
  try{port=chrome.runtime.connectNative("local.bomaklc.review");}
  catch{throw Error(notFound);}
  let pending,connected=true,received=false;
  const fail=()=>{
    connected=false;
    pending?.reject(Error(received?"连接已断开。请在 App 中核对当前状态。":notFound));
    refresh();
  };
  port.onDisconnect.addListener(()=>{
    void chrome.runtime.lastError;
    fail();
    if(channel===link && !working)status("连接已断开。请返回 App，重新连接原浏览器。",true);
  });
  port.onMessage.addListener(reply=>{
    if(!pending || !reply || typeof reply!=="object")return fail();
    received=true;
    if(reply.error){
      pending.reject(Error(reply.error==="profile"?"这不是导出时的浏览器用户，或书签已变动。请回 App 核对来源。":"核对未通过。请回 App 检查连接与授权状态。"));
    }else pending.resolve(reply);
  });
  const link={
    direct:true,
    get connected(){return connected;},
    close(){fail();port.disconnect();},
    async ask(message){
      requireThat(connected && !pending,"连接已关闭或正在使用。");
      let timer;
      try{
        return await new Promise((resolve,reject)=>{
          pending={resolve,reject};
          timer=setTimeout(()=>link.close(),20000);
          port.postMessage(message);
        });
      }finally{clearTimeout(timer);pending=null;}
    }
  };
  return link;
}
bind("direct",async()=>{
  start();
  requireThat(await chrome.permissions.request({permissions:["management"]}),"未获准核对其他扩展，不会移除书签。");
  const browser=await currentBrowser();
  await syncGate();
  status("正在核对这个用户的书签…");
  const source=await nativeSource(await chrome.bookmarks.getTree());
  const link=channel=openLink();
  try{
    const {size,digest,exportHash}=await link.ask({op:"open",source,browser});
    requireThat(Number.isSafeInteger(size) && size>0 && size<=fileTypes.plan[1] && /^[a-f0-9]{64}$/.test(exportHash),"无法核对本次导出。");
    const raw=new Uint8Array(size);
    for(let pos=0;pos<size;){
      const {chunk}=await link.ask({op:"next"});
      requireThat(typeof chunk==="string" && chunk.length===Math.min(192*1024,size-pos),"清理范围传输不完整。");
      const bytes=new TextEncoder().encode(chunk);
      requireThat(bytes.length===chunk.length,"清理范围编码错误。");
      raw.set(bytes,pos);pos+=bytes.length;
    }
    requireThat(await sha(raw)===digest,"清理范围核对失败。");
    Object.assign(link,{raw,plan:JSON.parse(new TextDecoder().decode(raw)),exportHash});
    record("direct","received",size);
    await checkExport();
  }catch(e){
    start();throw e;
  }
});
async function checkFolder(dir) {
  for await(const key of dir.keys()) requireThat(["plan.json","Recovery.html",".DS_Store"].includes(key),"文件夹不是新的，或已被使用。请回 App 查看本次结果。");
}
bind("pair",async()=>{
  reset();channel=planFile=cleanFile=null;
  if(typeof window.showDirectoryPicker!=="function"){
    const file=await openFile(".json","选择恢复文件夹中的 plan.json");
    const {plan:request}=await readPlan(file);
    requireThat(/^[a-f0-9]{64}$/.test(request?.app_commitment),"不是 App 清理清单。请选择本次恢复文件夹里的 plan.json。");
    requireThat(/^[a-f0-9]{64}$/.test(request.recovery_sha256),"清单缺少有效的恢复文件指纹。请在新版 App 中重新预览清理范围，再选择新生成的 plan.json。");
    planFile=file;channel={manual:true};
    $("plan-name").textContent="已选择 "+file.name+"。恢复文件由 App 自动核对。";
    status("");show("connect");return;
  }
  const dir=await window.showDirectoryPicker({mode:"readwrite"});
  requireThat(/^BomaklC-[a-zA-Z0-9]+$/.test(dir.name),"请选择 App 新建的专用请求文件夹。");
  await checkFolder(dir);
  await dir.getFileHandle("Recovery.html").catch(()=>{throw Error("未找到 Recovery.html。请选择新版 App 创建的恢复文件夹。");});
  planFile=await dir.getFileHandle("plan.json");channel=dir;
  $("plan-name").textContent="已连接 "+dir.name;status("");show("connect");
});
bind("plan",async()=>{const f=await openFile(".json","BomaklC 清理清单");reset();channel=cleanFile=null;planFile=f;$("plan-name").textContent=f.name;status("");show("connect");});
bind("clean",async()=>{
  const f=await openFile(".html","整理后的 HTML");reset();cleanFile=f;$("clean-name").textContent=f.name;
  $("check").textContent="允许检查其他扩展并预览";
  $("check").hidden=$("reason").hidden=false;status("");
  if(await chrome.permissions.contains({permissions:["management"]})){
    $("check").textContent="重新核对";$("reason").hidden=true;await checkExport();
  }
});
bind("check",async()=>{
  reset();
  requireThat(planFile && cleanFile,"请先选择清理清单和整理后的 HTML。");
  requireThat(await chrome.permissions.request({permissions:["management"]}),"未获准核对其他扩展；不会移除书签。");
  await checkExport();
});
async function checkExport(){
  status("正在与浏览器中的书签逐条核对…");
  const result=await verify();
  if(channel?.direct){
    $("backup-note").textContent="已核对原书签和恢复备份。授权后，还需在 App 最终确认。";
  }else if(channel?.manual){
    $("backup-note").textContent="清单中的恢复指纹与书签一致。App 会在确认时核对磁盘上的恢复文件。";
  }else if(channel){
    const file=await channel.getFileHandle("Recovery.html");
    requireThat(await sha(await read(file,"recovery"))===result.recoveryHash,"恢复文件与当前书签不一致。未移除，请回 App 重新核对。");
    recovery=file;
    $("backup-note").textContent="App 已保存恢复文件 Recovery.html，浏览器核对通过。";
  }
  checked=result;
  $("removal").hidden=false;$("undo").hidden=true;
  $("backup").hidden=!!channel;$("approval").hidden=!backupVerified();
  $("scope").textContent=checked.browser+" · "+(checked.migrated?"将移除已迁移的原件，不含标记排除项":"仅移除审阅标记项")+" · "+checked.candidates.length+" 条";
  $("transfer").hidden=!checked.migrated;
  $("remove").textContent=channel?.manual?"下载授权文件，回 App 确认":channel?"授权后回 App 确认":"移除已标记条目";
  for(const e of checked.entries){const li=document.createElement("li");li.textContent=e.path.join(" / ")+"　›　"+e.title+"　"+e.url;$("items").append(li);}
  show("preview");
  status(channel?"尚未移除任何书签。":"请先另存恢复文件。");
}
bind("backup",async()=>{
  requireThat(!channel && checked,"请先核对旧版清单。");
  const handle=await pickNew("BomaklC-原始收藏恢复.html");
  recovery=await save(handle,checked.backup);$("approval").hidden=false;status("恢复文件已回读核实："+recovery.name+"。原始书签尚未变更。");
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
async function writeMarker(dir,name,value) {
  const file=await dir.getFileHandle(name,{create:true});
  await save(file,JSON.stringify(value),"marker");
}
async function waitForApp(dir,request) {
  const receipt=crypto.randomUUID();
  const ready={digest:request.digest,count:request.candidates.length,nonce:crypto.randomUUID(),expires:Date.now()+120000,receipt_hash:await sha(receipt)};
  ready.recovery_hash=request.recoveryHash;
  $("manual-confirm").hidden=!dir.manual;
  if(dir.direct){
    const result=await dir.ask({op:"ready",value:ready});
    requireThat(result.waiting===true,"App 未接受授权。");
    $("cancel-direct").hidden=false;
    $("cancel-direct").onclick=()=>{dir.close();};
  }else if(dir.manual) download("ready.json",JSON.stringify(ready));
  else {
    await checkFolder(dir);
    await writeMarker(dir,"ready.json",ready);
  }
  show("waiting");status("已授权，等待 App 确认。");
  while(Date.now()<ready.expires) {
    let file,reply;
    if(dir.direct){
      await new Promise(resolve=>setTimeout(resolve,700));
      const response=await dir.ask({op:"poll"});
      if(response.waiting===true)continue;
      reply=response.confirmation;
      $("cancel-direct").hidden=true;
    }else if(dir.manual) file=await receiveFile("confirm-file","cancel-confirm",".json",ready.expires);
    else {
      await new Promise(resolve=>setTimeout(resolve,800));
      try {file=await dir.getFileHandle("confirm.json");}catch(e){if(e.name==="NotFoundError")continue;throw e;}
    }
    try {
      if(!dir.direct) reply=JSON.parse(new TextDecoder().decode(await read(file,"marker")));
      requireThat(Date.now()<ready.expires && Object.keys(ready).every(k=>reply?.[k]===ready[k]),"App 确认无效。");
      requireThat(typeof reply.app_proof==="string" && await sha(reply.app_proof)===request.commitment,"确认不是由本次 App 请求签发。");
    } catch(e) {
      record("confirm","rejected");
      if(!dir.manual) throw e;
      status("文件不匹配，尚未移除。请在授权到期前重新选择这次恢复文件夹中的 confirm.json。",true);
      continue;
    }
    record("confirm","verified");
    return {...ready,receipt};
  }
  throw Error("授权已过期，没有移除书签。");
}
bind("remove",async()=>{
  requireThat(backupVerified() && $("external").checked && $("count").value===String(checked.candidates.length),"请先核对条数与外部同步状态。");
  const original=checked, backupFile=recovery,dir=channel;
  requireThat(!original.migrated || (dir && $("imported").checked),"请先核实目标浏览器已导入。");
  try {
    await exclusive(async()=>{
      const ready=dir?await waitForApp(dir,original):null;
      status("正在重新核对书签和备份，请勿关闭或编辑书签。");
      const fresh=await verify();
      requireThat(fresh.digest===original.digest && fresh.source===original.source && fresh.exportHash===original.exportHash
        && JSON.stringify(fresh.candidates)===JSON.stringify(original.candidates) && fresh.backup===original.backup,"预览已过期，需要重新核对。");
      // File mode relies on the app's proof after it re-reads Recovery.html.
      if(!dir?.manual && !dir?.direct) requireThat(await sha(await read(backupFile,"recovery"))===fresh.recoveryHash,"恢复文件已变化，未删除任何原始项。");
      requireThat((!ready||Date.now()<ready.expires) && $("external").checked && (!fresh.migrated||$("imported").checked) && $("count").value===String(fresh.candidates.length),"授权已过期或确认已取消。");
      // Invalidate before the first mutation. A crash or a second tab cannot replay the plan.
      await forgetBindings(["session","undo"]);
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
      record("remove","completed");
      try {
        // Retain only the matching backup digest, original IDs and parent fingerprints.
        record("undo",await saveBinding("undo",{digest:await sha(fresh.backup),rows:fresh.restore}));
      } catch {
        record("undo","write_failed");
        status("已移除 "+done+" 条，未能保存一键撤销凭据。仍可手动导入已核实的恢复 HTML："+(backupFile?.name??"Recovery.html"));return;
      }
      if(dir?.direct){
        try{
          requireThat((await dir.ask({op:"done",value:ready})).complete===true,"回执未确认。");
          status("已移除 "+done+" 条，App 已收到结果。如需撤销，请点「恢复书签」。");
        }catch{status("已移除 "+done+" 条，但未收到 App 回应。请核对结果，不要重试。",true);}
        return;
      }
      if(dir?.manual){
        try {download("done.json",JSON.stringify(ready));}
        catch {status("已移除 "+done+" 条，但无法下载回执，请勿重试。");return;}
        status("已移除 "+done+" 条。请在 App 点「导入回执」，选择刚下载的 done.json。若未下载请核对浏览器，不要重试。可用 Recovery.html 恢复。");
        return;
      }
      if(dir)try{await writeMarker(dir,"done.json",ready);}catch{status("已移除 "+done+" 条，但无法回传回执，请勿重试。");return;}
      status("已移除 "+done+" 条。如需撤销，点「恢复书签」并选择 "+backupFile.name+"。");
    });
  } finally {start();}
});
$("external").onchange=$("imported").onchange=$("count").oninput=refresh;

async function restoreItems(handle) {
  await syncGate();
  const undo=await loadBinding("undo"), bytes=await read(handle,"recovery");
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
  await currentBrowser();reset();
  const file=await openFile(".html","上次原始收藏恢复文件");
  const rows=await restoreItems(file);restorePreview={file,length:rows.length};
  $("scope").textContent="恢复 "+rows.length+" 条书签";
  $("removal").hidden=true;$("undo").hidden=false;
  for(const r of rows){const li=document.createElement("li");li.textContent=r.title+"　"+r.url;$("items").append(li);}
  show("preview");status("拟恢复 "+rows.length+" 条至原文件夹。请核实没有通过其他方式恢复，再输入数量确认。");
});
bind("restore-apply",async()=>{
  const state=restorePreview;
  requireThat(state && $("restore-external").checked && $("restore-count").value===String(state.length),"尚未确认恢复。");
  let done=0,changed=false;
  try {
    await exclusive(async()=>{
      const rows=await restoreItems(state.file);
      requireThat(rows.length===state.length,"预览已过期。");
      await forgetBindings(["undo"]);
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
  finally{start();}
});
$("restore-external").onchange=$("restore-count").oninput=refresh;
if(globalThis.chrome?.runtime?.id) {
  if(typeof window.showDirectoryPicker!=="function") $("pair-hint").textContent="在 App 点「定位清理清单」，只选 plan.json，不选审计报告";
  $("standalone").hidden=true;
  $("flow").hidden=false;
  try {
    $("browser").textContent=await currentBrowser();
    const {session}=await chrome.storage.local.get("session");
    if(session) $("capture-hint").textContent="重新保存会使上一次的连接失效";
  }catch(e){status(e.message,true);}
}
