// Launched only by the explicitly opted-in Rust test. No existing browser/profile is used.
import {spawn} from "node:child_process";
import {once} from "node:events";
import {readFile,writeFile,cp,readdir} from "node:fs/promises";
import {join} from "node:path";
import assert from "node:assert/strict";
const [exe,dir,phase]=process.argv.slice(2);
const manual=process.env.BOMAKLC_QA_NO_PICKERS==="1";
const helper=join(dir,"browser-helper");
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
  async function downloaded(name){
    for(let i=0;i<120;i++){
      try{return await readFile(join(dir,name),"utf8");}
      catch(e){if(e.code!=="ENOENT")throw e;}
      await new Promise(r=>setTimeout(r,40));
    }
    throw Error("Missing download "+name+": "+await run("return document.getElementById('status').textContent"));
  }
  assert.equal(await run('return document.getElementById("developer").open;'),false);
  if(phase!=="direct")await run('document.querySelector("#developer summary").click();');
  if(manual){
    await rpc("Browser.setDownloadBehavior",{behavior:"allow",downloadPath:dir});
    await run(`window.showDirectoryPicker=window.showOpenFilePicker=window.showSaveFilePicker=undefined;
      window.qaInputs=[];
      HTMLInputElement.prototype.click=function(){
        if(this.type!=="file")throw Error("Unexpected input");
        const dt=new DataTransfer();
        for(const [name,text] of qaInputs)dt.items.add(new File([text],name));
        this.files=dt.files;this.dispatchEvent(new Event('change'));
      };`);
  }
  if(phase==="capture"){
    assert.equal(await run(`return ["start","connect","preview","waiting"].filter(id=>!document.getElementById(id).hidden).join();`),"start");
    const initial=await run(`const b=chrome.bookmarks;const root=(await b.getTree())[0].children.find(r=>r.folderType==='bookmarks-bar' && r.syncing===false);
      const folder=await b.create({parentId:root.id,title:'QA & 测试'});const data={parentId:folder.id,title:'Twin <&>',url:'https://fixture.invalid/twin'};
      const a=await b.create(data),c=await b.create(data);
      await chrome.storage.local.set({qa:{keep:a.id,remove:c.id,folder:folder.id}});
      window.capturing=qaClick('capture');if(window.showSaveFilePicker)return capturing;`);
    const bound="BomaklC-绑定收藏.html";
    if(manual){
      const content=await downloaded(bound);
      assert.equal(await run(`const {saveBinding}=await import("./bindings.mjs");
        const rows=Array.from({length:220000},(_,i)=>({id:String(i),ref:crypto.randomUUID(),stamp:"a".repeat(64),local:true}));
        return saveBinding("qaLarge",{rows});`),"database");
      assert.equal(await run("return !!(await chrome.storage.local.get('session')).session"),false);
      assert.match(await run("qaInputs="+JSON.stringify([[bound,content]])+";await qaClick('read-back');return capturing;"),/已保存绑定 HTML/);
      await writeFile(join(dir,"source.html"),content,{flag:"wx"});
    }else{
      assert.match(initial,/已保存绑定 HTML/);
      await writeFile(join(dir,"source.html"),await run("return qaText('BomaklC-绑定收藏.html');"),{flag:"wx"});
    }
    console.log(ver.product,"bound two synthetic duplicates with real chrome.bookmarks and durable local storage.");
  } else if(phase==="direct"){
    await run(`window.showDirectoryPicker=window.showOpenFilePicker=window.showSaveFilePicker=undefined;
      HTMLInputElement.prototype.click=()=>{throw Error("Unexpected file picker")};
      HTMLAnchorElement.prototype.click=()=>{throw Error("Unexpected download")};`);
    assert.equal(await run("return document.getElementById('developer').open"),false);
    assert.match(await run("await qaClick('direct'); return document.getElementById('scope').textContent||document.getElementById('status').textContent;"),/1 条/);
    assert.equal(await run("return document.getElementById('remove').disabled"),true);
    await run(`document.getElementById('external').checked=true;document.getElementById('count').value='1';
        document.getElementById('imported').checked=true;document.getElementById('count').dispatchEvent(new Event('input'));window.pendingRemoval=qaClick("remove");`);
    assert.equal(await run(`for(let i=0;i<100;i++){
      if(!document.getElementById("waiting").hidden)return (await chrome.bookmarks.getChildren((await chrome.storage.local.get('qa')).qa.folder)).length;
      await new Promise(r=>setTimeout(r,35));
    } throw Error(document.getElementById("status").textContent)`),2);
    console.log("ready");
    await once(process.stdin,"data");
    assert.match(await run("return pendingRemoval;"),/已移除 1 条，App 已收到结果/);
    assert.equal(await run(`const {qa}=await chrome.storage.local.get('qa');const children=await chrome.bookmarks.getChildren(qa.folder);
      return children.length===1 && children[0].id===qa.remove;`),true);
  } else {
    if(manual){
      assert.equal(await run(`const {loadBinding,forgetBindings}=await import("./bindings.mjs");
        const value=await loadBinding("qaLarge");
        await forgetBindings(["qaLarge"]);
        return value.rows.length===220000 && value.rows.at(-1).id==="219999" && !(await loadBinding("qaLarge"));`),true);
      assert.equal(await run(`qaInputs=[["reviewed-bookmarks.review-audit.json",JSON.stringify({
        schema_version:"bookmark-review-audit-v1",removed_items:[]
      }).padEnd(43025102)]];
        const error=await qaClick("pair");
        return error.includes("审计报告") && error.includes("定位清理清单") &&
          document.getElementById("log-view").value.includes("plan review_audit bytes=43025102") &&
          document.getElementById("connect").hidden && document.getElementById("remove").disabled;`),true);
      assert.equal(await run(`qaInputs=[["plan.json",JSON.stringify({schema:"bomaklc-migrated-cleanup-v1",
          app_commitment:"a".repeat(64),recovery_sha256:"b".repeat(64),
          source_sha256:"c".repeat(64),export_sha256:"d".repeat(64),
          removed:Array.from({length:1103197},(_,i)=>"00000000-0000-4000-8000-"+i.toString(16).padStart(12,"0"))}).padEnd(43025102)]];
        await qaClick("pair");
        const ok=!document.getElementById("connect").hidden &&
          document.getElementById("log-view").value.includes("plan read bytes=43025102") &&
          document.getElementById("remove").disabled;
        await qaClick("back");
        return ok;`),true);
    }
    for(const name of ["clean.html","plan.json"]){
      const bytes=await readFile(join(dir,name),"utf8");
      await run("const w=await (await qaFile("+JSON.stringify(name)+")).createWritable();await w.write("+JSON.stringify(bytes)+");await w.close();");
    }
    const migration=phase==="migrate";
    if(JSON.parse(await readFile(join(dir,"plan.json"),"utf8")).native_browser){
      await run('const {forgetBindings}=await import("./bindings.mjs");await forgetBindings(["session"]);');
    }
    let channel;
    if(migration){
      const [folder]= (await readdir(dir)).filter(n=>n.startsWith("BomaklC-"));
      channel=join(dir,folder);
      const backup=await readFile(join(channel,"Recovery.html"),"utf8");
      if(manual){
        await run(`window.usePlan=async tamper=>{
          const text=await qaText("plan.json");
          qaInputs=[["plan.json",tamper?JSON.stringify({...JSON.parse(text),recovery_sha256:"0".repeat(64)}):text]];
          await qaClick("pair");
          if(document.getElementById("connect").hidden)throw Error(document.getElementById("status").textContent);
          qaInputs=[["clean.html",await qaText("clean.html")]];
          return qaClick("clean");
        };`);
        assert.match(await run("return usePlan(true);"),/恢复.*不一致/);
        assert.equal(await run("return document.getElementById('remove').disabled"),true);
        await run("await qaClick('back');await usePlan(false);");
      }else{
      await run(`window.qaDir=await qaRoot.getDirectoryHandle("BomaklC-Test",{create:true});
        const f=await qaDir.getFileHandle("plan.json",{create:true}),w=await f.createWritable();
        await w.write(await qaText("plan.json"));await w.close();
        window.writeBackup=async text=>{const h=await qaDir.getFileHandle("Recovery.html",{create:true});const out=await h.createWritable();await out.write(text);await out.close();};
        await writeBackup("invalid");
        window.showDirectoryPicker=async()=>qaDir;
        await qaClick("pair");qaNext="clean.html";await qaClick("clean");`);
      assert.match(await run("return document.getElementById('status').textContent"),/恢复文件与当前书签不一致/);
      assert.equal(await run("return document.getElementById('remove').disabled"),true);
      await run("await writeBackup("+JSON.stringify(backup)+");await qaClick('clean');");
      }
    }else await run("qaNext='plan.json';await qaClick('plan');qaNext='clean.html';await qaClick('clean');");
    assert.match(await run("return document.getElementById('scope').textContent || document.getElementById('status').textContent;"),/1 条/);
    assert.equal(await run("return !document.getElementById('preview').hidden && document.getElementById('start').hidden;"),true);
    if(!migration) assert.match(await run("return qaClick('backup');"),/恢复文件已回读核实/);
    if(migration){
      assert.equal(await run("return document.getElementById('backup').hidden && !document.getElementById('approval').hidden"),true);
      await run(`document.getElementById('external').checked=true;document.getElementById('count').value='1';
        document.getElementById('imported').checked=true;document.getElementById('count').dispatchEvent(new Event('input'));window.pendingRemoval=qaClick("remove");`);
      if(manual){
        await downloaded("ready.json");
        assert.equal(await run("return (await chrome.bookmarks.getChildren((await chrome.storage.local.get('qa')).qa.folder)).length"),2);
      }else{
      const ready=await run(`for(let i=0;i<100;i++){
        try{const f=await qaDir.getFileHandle("ready.json");const text=await(await f.getFile()).text();if(text)return text;}catch{}
        await new Promise(r=>setTimeout(r,25));
      }throw Error(document.getElementById('status').textContent);`);
      await writeFile(join(channel,"ready.json"),ready,{flag:"wx"});
      }
      console.log("ready");
      await once(process.stdin,"data");
      const confirm=await readFile(join(channel,"confirm.json"),"utf8");
      if(manual){
        await run("qaInputs=[['confirm.json','{}']];await qaClick('confirm-file');");
        assert.match(await run("return document.getElementById('status').textContent;"),/文件不匹配/);
        assert.equal(await run("return (await chrome.bookmarks.getChildren((await chrome.storage.local.get('qa')).qa.folder)).length"),2);
        assert.match(await run("qaInputs="+JSON.stringify([["confirm.json",confirm]])+";await qaClick('confirm-file');return pendingRemoval;"),/已移除 1 条/);
        await downloaded("done.json");
        await run("qaInputs="+JSON.stringify([["Recovery.html",await readFile(join(channel,"Recovery.html"),"utf8")]])+";");
      }else{
      await run("const w=await(await qaDir.getFileHandle('confirm.json',{create:true})).createWritable();await w.write("+JSON.stringify(confirm)+");await w.close();");
      assert.match(await run("return pendingRemoval;"),/已移除 1 条/);
      const done=await run("return (await(await qaDir.getFileHandle('done.json')).getFile()).text();");
      await writeFile(join(channel,"done.json"),done,{flag:"wx"});
      await run("window.showOpenFilePicker=async()=>[await qaDir.getFileHandle('Recovery.html')];");
      }
    }else assert.match(await run(`document.getElementById('external').checked=true;document.getElementById('count').value='1';document.getElementById('count').dispatchEvent(new Event('input'));return qaClick('remove');`),/已移除 1 条/);
    assert.equal(await run(`const {qa}=await chrome.storage.local.get('qa');const children=await chrome.bookmarks.getChildren(qa.folder);
      return children.length===1 && children[0].id===qa.${migration?"remove":"keep"};`),true);
    assert.match(await run("qaNext='BomaklC-原始收藏恢复.html';return qaClick('restore');"),/拟恢复 1 条/);
    assert.match(await run(`document.getElementById('restore-external').checked=true;document.getElementById('restore-count').value='1';document.getElementById('restore-count').dispatchEvent(new Event('input'));return qaClick('restore-apply');`),/已将 1 条收藏恢复/);
    assert.equal(await run(`const {qa}=await chrome.storage.local.get('qa');const rows=await chrome.bookmarks.getChildren(qa.folder);
      return rows.length===2 && rows.some(n=>n.id===qa.${migration?"remove":"keep"}) && !rows.some(n=>n.id===qa.${migration?"keep":"remove"}) && rows.every(n=>n.title==='Twin <&>' && n.url==='https://fixture.invalid/twin');`),true);
    assert.match(await run("qaNext='BomaklC-原始收藏恢复.html';return qaClick('restore');"),/不是本配置最近一次/);
    const logs=await run("return document.getElementById('log-view').value");
    assert.match(logs,/plan read bytes=/);
    assert.doesNotMatch(logs,/fixture\.invalid|Twin|\.html|[a-f0-9]{64}/);
    console.log(ver.product,"verified exact-ID deletion, unchanged twin, restoration into original folder and replay rejection.");
  }
} finally {
  if(browser.exitCode===null && !browser.signalCode)await rpc("Browser.close").catch(()=>{});
  await closed;clearTimeout(limit);
}
