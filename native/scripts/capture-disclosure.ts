import { launchApp, injectSession, injectEvent } from '../../e2e/helpers';
import { writeFile } from 'node:fs/promises';
const a=await launchApp({language:'en'});
try {
 await a.page.evaluate(()=>{for(const style of document.querySelectorAll("style")){if(style.textContent?.includes("animation-duration: 0s !important"))style.remove()}});
 await a.page.emulateMedia({reducedMotion:"no-preference"});
 await a.app.evaluate(({BrowserWindow,ipcMain})=>{BrowserWindow.getAllWindows()[0].setSize(1280,820);ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}));});
 const id=await injectSession(a.page,{sessionId:'disclosure-original'}); const turn='disclosure-turn';
 const send=(event:Record<string,unknown>)=>injectEvent(a.page,{type:'session.event',session_id:id,turn_id:turn,event});
 const user={schema_version:'oma.event.v1',event_id:'disclosure-user',session_id:id,turn_id:turn,type:'user.message',data:{text:'Verify native disclosure behavior',input_kind:'steering',outcome:'startedNewTurn'}};
 await injectEvent(a.page,{type:'session.steering',session_id:id,turn_id:turn,text:user.data.text,outcome:'startedNewTurn',openma_event:user});
 await send({sessionUpdate:'agent_message_chunk',content:{type:'text',text:'Interim paragraph with fixed typography. '.repeat(18)},_meta:{codex:{phase:'commentary'}}});
 await send({sessionUpdate:'agent_thought_chunk',content:{type:'text',text:'Planning paragraph with **visible details**.\n\nSecond thought line.'}});
 await send({sessionUpdate:'tool_call',toolCallId:'read-1',title:'Read file',kind:'read',status:'completed',rawInput:{path:'README.md'},rawOutput:'File content\nTwo lines.'});
 await send({sessionUpdate:'tool_call',toolCallId:'edit-1',title:'Edit file',kind:'edit',status:'completed',rawInput:{path:'README.md',text:'updated'},rawOutput:'Edit complete'});
 await send({sessionUpdate:'agent_message_chunk',content:{type:'text',text:'Final answer remains visible.'},_meta:{codex:{phase:'final_answer'}}});
 await injectEvent(a.page,{type:'session.complete',session_id:id,turn_id:turn,stop_reason:'end_turn'});
 const root=a.page.locator(`[data-turn-id="${turn}"]`);const trigger=root.locator('[data-session-process-state] > [data-chat-reasoning-trigger]');
 await trigger.waitFor();await a.page.waitForTimeout(500);
 const snap=()=>root.evaluate(el=>({ancestors:(()=>{const result=[];let p=el.parentElement;while(p){result.push({tag:p.tagName,slot:p.getAttribute('data-slot'),cls:p.className,padding:p.style.paddingBottom,computedPadding:getComputedStyle(p).paddingBottom,scrollTop:p.scrollTop,scrollHeight:p.scrollHeight,clientHeight:p.clientHeight});p=p.parentElement;}return result})(),trigger:el.querySelector('[data-session-process-state] > [data-chat-reasoning-trigger]')?.getBoundingClientRect().toJSON(),controls:[...el.querySelectorAll('button')].map(b=>({text:b.textContent,expanded:b.getAttribute('aria-expanded')})),body:el.querySelector('[data-session-process-activity]')?.getBoundingClientRect().toJSON(),paragraphs:[...el.querySelectorAll('[data-session-process-activity] p')].map(p=>({text:p.textContent,rect:p.getBoundingClientRect().toJSON(),font:getComputedStyle(p).font,transform:getComputedStyle(p).transform})),clips:[...el.querySelectorAll('.reasoning-collapse-inner')].map(c=>({rect:c.getBoundingClientRect().toJSON(),opacity:getComputedStyle(c).opacity,hidden:c.hasAttribute('hidden'),inert:c.hasAttribute('inert')}))}));
 const initial=await snap();await trigger.click();await a.page.waitForTimeout(500);const opened=await snap();
 await trigger.click();await a.page.waitForTimeout(65);const middle=await snap();await a.page.waitForTimeout(500);const closed=await snap();
 await a.page.emulateMedia({reducedMotion:'reduce'});await trigger.click();await a.page.waitForTimeout(80);const reducedOpened=await snap();
 await writeFile('../migration/original-disclosure.json',JSON.stringify({initial,opened,middle,closed,reducedOpened},null,2));
 await a.page.screenshot({path:'../validation/original-disclosure.png'});
 console.log('Captured original process mount, width, collapse and reduced-motion behavior.');
} finally {await a.cleanup();}
