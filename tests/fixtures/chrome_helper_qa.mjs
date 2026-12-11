// Launched only by the explicitly opted-in Rust test. No existing browser/profile is used.
import {spawn} from "node:child_process";
import {once} from "node:events";
import {readFile,writeFile,cp} from "node:fs/promises";
import {join} from "node:path";
import assert from "node:assert/strict";
const [exe,dir,phase]=process.argv.slice(2);
const helper=join(dir,"helper");
if(phase==="capture"){
  await cp("browser-helper",helper,{recursive:true,errorOnExist:true,force:false});
  // Headless Chrome cannot answer a permission prompt: pregrant only the same permission
  // requested in step 2. The tested page, safety checks and browser APIs remain unmodified.
  const file=join(helper,"manifest.json"),m=JSON.parse(await readFile(file,"utf8"));
  m.permissions.push(...m.optional_permissions);delete m.optional_permissions;
  await writeFile(file,JSON.stringify(m));
}
const browser=spawn(exe,["--headless=new","--user-data-dir="+join(dir,"profile"),"--remote-debugging-pipe","--enable-unsafe-extension-debugging",
  "--disable-background-networking","--disable-sync","--disable-component-update","--disable-default-apps","--no-first-run","--no-default-browser-check",
  "--proxy-server=127.0.0.1:9","--host-resolver-rules=MAP * ~NOTFOUND","--use-mock-keychain","--password-store=basic","about:blank"],{stdio:["ignore","ignore","ignore","pipe","pipe"]});
const closed=once(browser,"close");let pending=new Map(),buffer="",id=0;
browser.stdio[4].on("data",b=>{buffer+=b;let end;while((end=buffer.indexOf("\0"))>=0){
  const m=JSON.parse(buffer.slice(0,end));buffer=buffer.slice(end+1);const p=pending.get(m.id);
  if(p){pending.delete(m.id);m.error?p.reject(Error(m.error.message)):p.resolve(m.result);}
}});
function rpc(method,params={},sessionId){const k=++id;return new Promise((resolve,reject)=>{
  pending.set(k,{resolve,reject});browser.stdio[3].write(JSON.stringify({id:k,method,params,sessionId})+"\0");
});}
const limit=setTimeout(()=>{browser.kill("SIGTERM");process.exitCode=1;},45000);
browser.once("exit",()=>{for(const p of pending.values())p.reject(Error("Temporary Chrome exited"));pending.clear();});
try{
  const ver=await rpc("Browser.getVersion");
  const {id:ext}=await rpc("Extensions.loadUnpacked",{path:helper});
  const {targetId}=await rpc("Target.createTarget",{url:"about:blank"});
  const {sessionId}=await rpc("Target.attachToTarget",{targetId,flatten:true});
  await rpc("Page.navigate",{url:"chrome-extension://"+ext+"/review.html"},sessionId);
  async function run(body){
    const r=await rpc("Runtime.evaluate",{expression:"(async()=>{"+body+"})()",awaitPromise:true,returnByValue:true,userGesture:true},sessionId);
    if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description||r.exceptionDetails.text);
    return r.result.value;
  }
  await run("if(document.readyState!=='complete')await new Promise(r=>addEventListener('load',r,{once:true}));");
  await run(`window.qaRoot=await navigator.storage.getDirectory();window.qaFile=name=>qaRoot.getFileHandle(name,{create:true});
    window.showSaveFilePicker=async({suggestedName})=>qaFile(suggestedName);
    window.showOpenFilePicker=async()=>[await qaFile(window.qaNext)];window.qaClick=async id=>{await document.getElementById(id).onclick();return document.getElementById('status').textContent;};
    window.qaText=async name=>(await (await qaFile(name)).getFile()).text();`);
  if(phase==="capture"){
    const initial=await run(`const b=chrome.bookmarks;const root=(await b.getTree())[0].children.find(r=>r.folderType==='bookmarks-bar' && r.syncing===false);
      const folder=await b.create({parentId:root.id,title:'QA & 测试'});const data={parentId:folder.id,title:'Twin <&>',url:'https://fixture.invalid/twin'};
      const a=await b.create(data),c=await b.create(data);
      await chrome.storage.local.set({qa:{keep:a.id,remove:c.id,folder:folder.id}});return qaClick('capture');`);
    assert.match(initial,/已保存绑定 HTML/);
    await writeFile(join(dir,"source.html"),await run("return qaText('BomaklC-绑定收藏.html');"),{flag:"wx"});
    console.log(ver.product,"bound two synthetic duplicates with real chrome.bookmarks and durable local storage.");
  } else {
    for(const name of ["clean.html","plan.json"]){
      const bytes=await readFile(join(dir,name),"utf8");
      await run("const w=await (await qaFile("+JSON.stringify(name)+")).createWritable();await w.write("+JSON.stringify(bytes)+");await w.close();");
    }
    await run("qaNext='plan.json';await qaClick('plan');qaNext='clean.html';await qaClick('clean');");
    assert.match(await run("return qaClick('check');"),/待从当前配置移除 1 条/);
    assert.match(await run("return qaClick('backup');"),/恢复文件已回读核实/);
    assert.match(await run(`document.getElementById('external').checked=true;document.getElementById('count').value='1';return qaClick('remove');`),/已移除 1 条/);
    assert.equal(await run(`const {qa}=await chrome.storage.local.get('qa');const children=await chrome.bookmarks.getChildren(qa.folder);
      return children.length===1 && children[0].id===qa.keep;`),true);
    assert.match(await run("qaNext='BomaklC-原始收藏恢复.html';return qaClick('restore');"),/拟恢复 1 条/);
    assert.match(await run(`document.getElementById('restore-external').checked=true;document.getElementById('restore-count').value='1';return qaClick('restore-apply');`),/已将 1 条收藏恢复/);
    assert.equal(await run(`const {qa}=await chrome.storage.local.get('qa');const rows=await chrome.bookmarks.getChildren(qa.folder);
      return rows.length===2 && rows.some(n=>n.id===qa.keep) && !rows.some(n=>n.id===qa.remove) && rows.every(n=>n.title==='Twin <&>' && n.url==='https://fixture.invalid/twin');`),true);
    assert.match(await run("qaNext='BomaklC-原始收藏恢复.html';return qaClick('restore');"),/不是本配置最近一次/);
    console.log(ver.product,"verified exact-ID deletion, unchanged twin, restoration into original folder and replay rejection.");
  }
} finally {
  if(browser.exitCode===null && !browser.signalCode)await rpc("Browser.close").catch(()=>{});
  await closed;clearTimeout(limit);
}
