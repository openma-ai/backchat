import{launchApp,injectSession,injectEvent}from'../../e2e/helpers';import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'});const records:any[]=[];
try{
 await a.page.evaluate(async()=>{const current=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...current.appearance,theme:"dark"}})});
 await a.app.evaluate(({BrowserWindow,ipcMain})=>{BrowserWindow.getAllWindows()[0].setSize(1280,820);ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}));});
 const id=await injectSession(a.page,{sessionId:'turn-layout-original'});const turn='parent';const root=a.page.locator(`[data-turn-id="${turn}"]`);
 const send=(event:any)=>injectEvent(a.page,{type:'session.event',session_id:id,turn_id:turn,event});
 const capture=async(name:string)=>{await a.page.waitForTimeout(120);records.push({name,...await root.evaluate(el=>({headers:el.querySelectorAll('[data-chat-reasoning-trigger]').length,sections:[...el.querySelectorAll('[data-session-process-state],[data-user-input-outside-process]')].map(e=>({kind:e.hasAttribute('data-session-process-state')?'activity':'input',open:e.getAttribute('data-state'),text:e.textContent})),groups:[...el.querySelectorAll('[data-collapsible-event-count]')].map(e=>({count:e.getAttribute('data-collapsible-event-count'),summary:e.querySelector('button')?.textContent})),fallback:[...el.querySelectorAll('[data-thinking-fallback]')].map(e=>({group:!!e.closest('[data-collapsible-event-count]'),text:e.textContent})),text:el.textContent}))});};
 const prompt={schema_version:'oma.event.v1',event_id:'prompt',session_id:id,turn_id:turn,type:'user.message',data:{text:'Verify original chronological process sections',input_kind:'steering',outcome:'startedNewTurn'}};
 await injectEvent(a.page,{type:'session.steering',session_id:id,turn_id:turn,text:prompt.data.text,outcome:'startedNewTurn',openma_event:prompt});
 await send({sessionUpdate:'tool_call',toolCallId:'before',title:'Before input',kind:'read',status:'completed'});await injectEvent(a.page,{type:'session.queue_update',session_id:id,mode:'single',active_turn_id:turn,queued:[]});await capture('waiting-single-tool');
 const event={schema_version:'oma.event.v1',event_id:'input',session_id:id,turn_id:'input',occurred_at:new Date().toISOString(),source:{kind:'user'},type:'user.message',data:{text:'User input must stay visible',input_kind:'steering',outcome:'injected',active_turn_id:turn}};
 await injectEvent(a.page,{type:'session.steering',session_id:id,turn_id:'input',active_turn_id:turn,outcome:'injected',text:event.data.text,requested_delivery:'llm_boundary',effective_delivery:'llm_boundary',openma_event:event});await capture('input-tail-fallback');
 await send({sessionUpdate:'tool_call',toolCallId:'after',title:'After input',kind:'read',status:'completed'});await capture('second-section-waits');
 await send({sessionUpdate:'agent_message_chunk',content:{type:'text',text:'Commentary while the completed group still owns waiting.'},_meta:{codex:{phase:'commentary'}}});await capture('commentary-keeps-group-wait');
 await send({sessionUpdate:'compaction_update',compactionId:'compact',status:'in_progress'});await capture('compaction-suppresses-wait');
 await send({sessionUpdate:'compaction_update',compactionId:'compact',status:'completed'});
 await send({sessionUpdate:'agent_message_chunk',content:{type:'text',text:'Final answer stays outside the process.'},_meta:{codex:{phase:'final_answer'}}});await injectEvent(a.page,{type:'session.complete',session_id:id,turn_id:turn,stop_reason:'end_turn'});await capture('complete-collapsed');
 await root.locator('[data-chat-reasoning-trigger]').click();await a.page.waitForTimeout(300);await capture('reopened-shared-sections');
 await a.page.screenshot({path:'../validation/turn-layout/original-sections.png'});await writeFile('../validation/turn-layout/original-sections.json',JSON.stringify(records,null,2));console.log('Captured',records.length,'original real Electron states');
}finally{await a.cleanup()}
