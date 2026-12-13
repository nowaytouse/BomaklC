import test from "node:test";
import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";
import {capture,validatePlan,preview,indexTree,removeVerified,nativeCandidates,sha} from "../browser-helper/bookmarks.mjs";
const tree=()=>[{id:"0",children:[{id:"1",parentId:"0",title:"Bar",syncing:false,children:
  ["4","5","6"].map(id=>({id,parentId:"1",title:"Same <&>",url:"https://fixture.invalid/same",dateAdded:123456,syncing:false}))}]}];
const plan=(s,removed)=>({schema:"bomaklc-source-cleanup-v1",source_sha256:s.source,export_sha256:"file-digest",removed});
test("native snapshot requires every occurrence, correct browser and unchanged local selection",async()=>{
  const {session}=await capture(tree(),"Brave");
  const stamps=session.rows.map(row=>row.stamp);
  const request={schema:"bomaklc-native-marked-v1",native_browser:"Brave",
    source_sha256:await sha(stamps.join("\n")),export_sha256:"output",
    app_commitment:"c".repeat(64),recovery_sha256:"d".repeat(64),removed:[stamps[1]]};
  const verify=(t,plan=request)=>nativeCandidates(t,"Brave",plan,"output");
  const matched=await verify(tree());
  assert.deepEqual(matched.map(row=>row.id),["5"]);
  await assert.rejects(nativeCandidates(tree(),"Chrome",request,"output"));
  await assert.rejects(nativeCandidates(tree(),"Brave",request,"other"));
  await assert.rejects(verify(tree(),{...request,removed:[stamps[1],stamps[1]]}));
  await assert.rejects(verify(tree(),{...request,app_commitment:undefined}));
  const changed=tree();
  changed[0].children[0].children[0].dateAdded++;
  await assert.rejects(verify(changed));
  const synced=tree();
  synced[0].children[0].children[1].syncing=true;
  await assert.rejects(preview(synced,await verify(synced)));
});
test("missing host explains how to connect without a picker; manual fallback works in Brave",async t=>{
  const html=await readFile(new URL("../browser-helper/review.html",import.meta.url),"utf8");
  const nodes=new Map([...html.matchAll(/id="([^"]+)"/g)].map(([,id])=>[id,{
    classList:{toggle(){}},replaceChildren(){},querySelector(){return {focus(){}}}
  }]));
  globalThis.window={};
  const request={app_commitment:"a".repeat(64),recovery_sha256:"b".repeat(64),schema:"bomaklc-migrated-cleanup-v1"};
  let selected=request;
  globalThis.document={getElementById:id=>nodes.get(id),createElement:()=>({
    click(){
      assert.equal(this.accept,".json");
      assert.ok(!this.multiple);
      this.files=[selected instanceof File?selected:new File([JSON.stringify(selected)],"plan.json")];
      this.onchange();
    }
  })};
  t.after(()=>{delete globalThis.window;delete globalThis.document;});
  await import("../browser-helper/review.mjs");
  const click=id=>nodes.get(id).onclick();
  let disconnected,pickers=0;
  t.mock.method(document,"createElement",()=>{pickers++;throw Error("unexpected picker");});
  Object.defineProperty(navigator,"userAgentData",{configurable:true,value:{brands:[{brand:"Brave"},{brand:"Chromium",version:"134"}]}});
  globalThis.chrome={
    extension:{inIncognitoContext:false},
    permissions:{request:async()=>true,contains:async()=>true},
    management:{getAll:async()=>[]},bookmarks:{getTree:async()=>tree()},
    runtime:{connectNative:()=>({
      onDisconnect:{addListener:fn=>{disconnected=fn;}},onMessage:{addListener(){}},
      postMessage:()=>queueMicrotask(disconnected),disconnect(){}
    })}
  };
  try{
    await click("direct");
    assert.match(nodes.get("status").textContent,/未连上 App.*连接浏览器/);
    assert.equal(nodes.get("remove").disabled,true);
    assert.equal(pickers,0);
  }finally{
    delete globalThis.chrome;
    delete navigator.userAgentData;
    t.mock.restoreAll();
  }
  await click("pair");
  assert.doesNotMatch(nodes.get("status").textContent,/not a function/);
  assert.equal(nodes.get("connect").hidden,false,nodes.get("status").textContent);
  assert.equal(nodes.get("remove").disabled,true);
  await click("back");
  const auditHeader='{"schema_version": "bookmark-review-audit-v1","removed_items":[]}';
  for(const filename of ["reviewed-bookmarks.review-audit.json","plan.json"]){
    selected=new File([auditHeader.padEnd(43025102)],filename);
    selected.arrayBuffer=async()=>{throw Error("should not read the full audit");};
    await click("pair");
    assert.match(nodes.get("status").textContent,/审计报告.*定位清理清单.*plan\.json/);
    assert.match(nodes.get("log-view").value,/plan review_audit bytes=43025102/);
    assert.doesNotMatch(nodes.get("log-view").value,/reviewed-bookmarks/);
    assert.equal(nodes.get("connect").hidden,true);
    assert.equal(nodes.get("remove").disabled,true);
  }
  const large={...request,source_sha256:"c".repeat(64),export_sha256:"d".repeat(64),
    removed:Array.from({length:1103197},(_,i)=>"00000000-0000-4000-8000-"+i.toString(16).padStart(12,"0"))};
  selected=new File([JSON.stringify(large).padEnd(43025102)],"plan.json");
  assert.equal(selected.size,43025102);
  await click("pair");
  assert.equal(nodes.get("connect").hidden,false,nodes.get("status").textContent);
  assert.match(nodes.get("log-view").value,/plan read bytes=43025102/);
  assert.equal(nodes.get("remove").disabled,true);
  await click("back");
  for(const [header,name,hint] of [
    ['{"content_requires_live_site":false,"site_preflight":{},"targets":[]}',"plan.json",/检测计划/],
    ['{"checksum":"test","roots":{"bookmark_bar":{}}}',"Bookmarks",/浏览器原始/],
    ['{"scope":"content","targets":[]}',"probe-plan.json",/检测计划/],
  ]){
    selected=new File([header],name);
    Object.defineProperty(selected,"size",{value:43025102});
    selected.arrayBuffer=async()=>{throw Error("must not read full file");};
    await click("pair");
    assert.match(nodes.get("status").textContent,hint);
    assert.equal(nodes.get("connect").hidden,true);
  }
  selected=new File(["<!DOCTYPE NETSCAPE-Bookmark-file-1>","x".repeat(9*1024*1024)],"private-title.html");
  await click("pair");
  assert.match(nodes.get("status").textContent,/HTML.*plan\.json/);
  assert.equal(nodes.get("connect").hidden,true);
  assert.doesNotMatch(nodes.get("log-view").value,/private-title|[a-f0-9]{64}|https?:/);
  assert.match(nodes.get("log-view").value,/wrong_type/);
  selected=new File(["{}"],"plan.json");
  Object.defineProperty(selected,"size",{value:129*1024*1024});
  await click("pair");
  assert.match(nodes.get("status").textContent,/129.*MiB.*128 MiB/);
  assert.match(nodes.get("log-view").value,/too_large/);
  assert.equal(nodes.get("remove").disabled,true);
  selected=new File(["{"],"private.json");
  await click("pair");
  assert.match(nodes.get("log-view").value,/invalid_format/);
  selected.arrayBuffer=async()=>{throw Error("private-path");};
  await click("pair");
  assert.match(nodes.get("status").textContent,/完整读取/);
  assert.match(nodes.get("log-view").value,/read_failed/);
  assert.doesNotMatch(nodes.get("log-view").value,/private/);
  nodes.get("clear-log").onclick();
  assert.equal(nodes.get("log-view").value,"");
  for(const digest of ["bad",undefined]){
    selected={...request,recovery_sha256:digest};
    await click("pair");
    assert.equal(nodes.get("connect").hidden,true);
    assert.match(nodes.get("status").textContent,/恢复/);
  }
  selected={schema:"bomaklc-source-cleanup-v1"};
  await click("pair");
  assert.equal(nodes.get("connect").hidden,true);
  assert.match(nodes.get("status").textContent,/清单/);
  window.showDirectoryPicker=async()=>{throw new DOMException("cancel","AbortError");};
  await click("pair");
  assert.match(nodes.get("status").textContent,/取消/);
  assert.equal(nodes.get("start").hidden,false);
  for(let i=0;i<45;i++)await click("pair");
  assert.equal(nodes.get("log-view").value.split("\n").length,80);
});
test("fingerprints preserve occurrence order across batches",async()=>{
  const nodes=tree(),bar=nodes[0].children[0];
  bar.children=Array.from({length:513},(_,i)=>({...bar.children[0],id:String(i+4)}));
  const {html,session}=await capture(nodes,"Brave");
  assert.deepEqual(session.rows.map(row=>row.id),bar.children.map(row=>row.id));
  assert.deepEqual(session.rows.map(row=>row.ref),[...html.matchAll(/DATA-BOMAKLC-REF="([^"]+)"/g)].map(m=>m[1]));
});
test("Brave migration selects exactly the exported occurrences, never the marked complement",async()=>{
  const {html,session:s}=await capture(tree(),"Brave");
  assert.match(html,/BomaklC Brave handoff/);
  const [a,b,c]=s.rows;
  const kept=[a.ref,c.ref];
  const request={...plan(s,kept),schema:"bomaklc-migrated-cleanup-v1"};
  assert.deepEqual(validatePlan(s,request,"file-digest",kept),[a,c]);
  assert.throws(()=>validatePlan(s,request,"file-digest",[b.ref]));
  assert.throws(()=>validatePlan(s,{...request,removed:[a.ref]},"file-digest",kept));
  assert.throws(()=>validatePlan(s,{...request,removed:[a.ref,a.ref]},"file-digest",kept));
});
test("exact duplicate is reviewed by occurrence and recovery contains only that link",async()=>{
  const t=tree(),{html,session:s}=await capture(t);
  assert.match(html,/^<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- BomaklC Chrome handoff v1/);
  const [a,b,c]=s.rows;
  const candidates=validatePlan(s,plan(s,[b.ref]),"file-digest",[a.ref,c.ref]);
  const v=await preview(t,candidates);
  assert.deepEqual(v.entries,[{title:"Same <&>",url:"https://fixture.invalid/same",path:["Bar"]}]);
  assert.equal((v.backup.match(/<DT><A /g)||[]).length,1);
  assert.match(v.backup,/Same &lt;&amp;&gt;/);assert(v.backup.includes('DATA-BOMAKLC-RESTORE="'+b.ref+'"'));
  const removed=[];
  assert.equal(await removeVerified(candidates,id=>indexTree(t).get(id),async id=>removed.push(id)),1);
  assert.deepEqual(removed,["5"]);
  const foreign=await capture(t);
  assert.throws(()=>validatePlan(foreign.session,plan(s,[b.ref]),"file-digest",[a.ref,c.ref]));
  assert.throws(()=>validatePlan(s,plan(s,[b.ref]),"wrong-digest",[a.ref,c.ref]));
  assert.throws(()=>validatePlan(s,plan(s,[a.ref]),"file-digest",[a.ref,c.ref]));
});
test("unknown sync, initially synced, parent change and managed nodes block",async()=>{
  for(const change of [
    t=>delete t[0].children[0].children[0].syncing,
    t=>{t[0].children[0].children[0].syncing=true;},
    t=>{t[0].children[0].title="Moved";},
    t=>{t[0].children[0].unmodifiable="managed";},
    t=>{t[0].children[0].children[0].dateAdded++;},
    t=>{t[0].children[0].children.shift();}
  ]){
    const t=tree(),{session:s}=await capture(t);change(t);
    await assert.rejects(preview(t,[s.rows[0]]));
  }
  const t=tree();t[0].children[0].children[0].syncing=true;
  const {session:s}=await capture(t);t[0].children[0].children[0].syncing=false;
  await assert.rejects(preview(t,[s.rows[0]]));
});
test("changed state after preview stops remaining work with exact acknowledgment",async()=>{
  const t=tree(),{session:s}=await capture(t);
  await preview(t,s.rows);const output=[];
  await assert.rejects(removeVerified(s.rows,id=>indexTree(t).get(id),async id=>{
    output.push(id);t[0].children[0].children[1].syncing=true;
  }),/1\/3/);
  assert.deepEqual(output,["4"]);
});
