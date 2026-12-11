import test from "node:test";
import assert from "node:assert/strict";
import {capture,validatePlan,preview,indexTree,removeVerified} from "../browser-helper/bookmarks.mjs";
const tree=()=>[{id:"0",children:[{id:"1",parentId:"0",title:"Bar",syncing:false,children:
  ["4","5","6"].map(id=>({id,parentId:"1",title:"Same <&>",url:"https://fixture.invalid/same",dateAdded:123456,syncing:false}))}]}];
const plan=(s,removed)=>({schema:"bomaklc-source-cleanup-v1",source_sha256:s.source,export_sha256:"file-digest",removed});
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
