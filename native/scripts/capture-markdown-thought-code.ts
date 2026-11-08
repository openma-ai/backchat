import {launchApp,injectSession,injectEvent} from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const app=await launchApp({language:'en'});const out=[];
const text='Plain thought with **bold** and `code`.\n\n# Heading\n\n- First\n- Second\n\n```rust\npub fn main() { println!("中文"); }\n```\n\n|A|B|\n|---|---|\n|1|2|';
try {
 await app.app.evaluate(({ipcMain})=>{ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}))});
 const id=await injectSession(app.page,{sessionId:'thought-style-proof'});
 await injectEvent(app.page,{type:'session.event',session_id:id,turn_id:'thought-style',event:{sessionUpdate:'agent_thought_chunk',content:{type:'text',text}}});
 await injectEvent(app.page,{type:'session.queue_update',session_id:id,mode:'single',active_turn_id:'thought-style',queued:[]});
 const thought=app.page.locator('[data-thought-block=true]');
 const process=app.page.locator('[data-session-process-state] > [data-chat-reasoning-trigger]');if(await process.getAttribute('aria-expanded')==='false')await process.click();
 await thought.locator('button').first().click();
 for(const state of ['live','settled']) {
  if(state==='settled')await injectEvent(app.page,{type:'session.complete',session_id:id,turn_id:'thought-style',stop_reason:'end_turn'});
  await app.page.waitForTimeout(1000);
  out.push({state,body:await thought.locator('[data-thought-stream-body]').evaluate(el=>({html:el.innerHTML,styles:[el,...el.querySelectorAll('*')].map(e=>{const s=getComputedStyle(e),r=e.getBoundingClientRect();return{tag:e.tagName,text:e.textContent,cls:e.className,rect:r.toJSON(),style:Object.fromEntries(['fontSize','lineHeight','fontWeight','fontFamily','color','marginTop','marginBottom','paddingTop','paddingBottom','paddingLeft','paddingRight','backgroundColor','letterSpacing'].map(k=>[k,(s as any)[k]]))}})}))});
 }
 const codes=['rust','typescript','python','json','html','unknown'];
 const sid=await injectSession(app.page,{sessionId:'code-style-proof'});const source=codes.map(language=>'```'+language+'\nconst value = "中文"; // comment\nfunction fn() { return 42; }\n```').join('\n\n');
 await injectEvent(app.page,{type:'session.event',session_id:sid,turn_id:'code-style',event:{sessionUpdate:'agent_message_chunk',content:{type:'text',text:source}}});await injectEvent(app.page,{type:'session.complete',session_id:sid,turn_id:'code-style'});await app.page.waitForTimeout(1200);
 out.push({state:'settled-code',codes:await app.page.locator('[data-session-turn-answer=true] pre').evaluateAll(els=>els.map(el=>({html:el.innerHTML,text:el.textContent,spans:[...el.querySelectorAll('*')].map(e=>({tag:e.tagName,cls:e.className,color:getComputedStyle(e).color,font:getComputedStyle(e).font,tracking:getComputedStyle(e).letterSpacing}))})))});
 await writeFile('../migration/original-markdown-thought-code.json',JSON.stringify(out,null,2));
} finally {await app.cleanup()}
