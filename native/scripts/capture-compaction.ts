import {launchApp,injectSession,injectEvent} from '../../e2e/helpers';
import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'});
try{
 await a.app.evaluate(({BrowserWindow,ipcMain})=>{BrowserWindow.getAllWindows()[0].setSize(1280,820);ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}));});
 const id=await injectSession(a.page,{sessionId:'compaction-original'}),turn='compaction-turn';
 const user={schema_version:'oma.event.v1',event_id:'compaction-user',session_id:id,turn_id:turn,type:'user.message',data:{text:'Compaction status and details',input_kind:'prompt',outcome:'startedNewTurn'}};
 await injectEvent(a.page,{type:'session.steering',session_id:id,turn_id:turn,text:user.data.text,outcome:'startedNewTurn',openma_event:user});
 for(const status of ['in_progress','completed','failed','cancelled','unknown']){
  const event:any={sessionUpdate:'compaction_update',compactionId:status,status};
  if(status!=='in_progress')event.summary=[{type:'text',text:'First **'+status+'** summary.\n\nUnicode 中文🙂 retained.'},{type:'image',data:'ignored'},{type:'text',text:' Final line.'}];
  if(status==='failed')event.error='Compaction failed at the original boundary.';
  await injectEvent(a.page,{type:'session.event',session_id:id,turn_id:turn,event});
 }
 await injectEvent(a.page,{type:'session.event',session_id:id,turn_id:turn,event:{sessionUpdate:'agent_message_chunk',content:{type:'text',text:'Answer survives every compaction state.'},_meta:{codex:{phase:'final_answer'}}}});
 await injectEvent(a.page,{type:'session.complete',session_id:id,turn_id:turn,stop_reason:'end_turn'});
 const process=a.page.locator(`[data-turn-id="${turn}"] [data-session-process-state] > [data-chat-reasoning-trigger]`);await process.waitFor();await process.click();await a.page.waitForTimeout(400);
 const snap=()=>a.page.locator('[data-compaction-id]').evaluateAll(es=>es.map(e=>{const s=e.querySelector('summary'),body=e.querySelector('details>div');return{id:e.getAttribute('data-compaction-id'),status:e.getAttribute('data-compaction-status'),text:e.textContent,rect:e.getBoundingClientRect().toJSON(),font:{size:getComputedStyle(e).fontSize,weight:getComputedStyle(e).fontWeight,lineHeight:getComputedStyle(e).lineHeight},details:e.querySelector('details')?.open,summary:s?{text:s.textContent,rect:s.getBoundingClientRect().toJSON(),font:{size:getComputedStyle(s).fontSize,weight:getComputedStyle(s).fontWeight,lineHeight:getComputedStyle(s).lineHeight},outline:getComputedStyle(s).outline}:null,body:body?{rect:body.getBoundingClientRect().toJSON(),text:body.textContent,font:{size:getComputedStyle(body).fontSize,weight:getComputedStyle(body).fontWeight,lineHeight:getComputedStyle(body).lineHeight}}:null,statusRole:e.querySelector('[role=status]')?.textContent}}));
 await a.page.locator('[data-compaction-id="in_progress"]').scrollIntoViewIfNeeded();await a.page.waitForTimeout(200);const closed=await snap();await a.page.locator('[data-compaction-id="completed"] summary').focus();await a.page.keyboard.press('Enter');await a.page.waitForTimeout(200);const enter=await snap();await a.page.keyboard.press('Space');await a.page.waitForTimeout(200);const space=await snap();
 await writeFile('../migration/original-compaction.json',JSON.stringify({closed,enter,space},null,2));await a.page.screenshot({path:'../validation/original-compaction.png'});console.log('Captured original five compaction states, text-only summaries, Enter/Space and status/error behavior.');
}finally{await a.cleanup()}
