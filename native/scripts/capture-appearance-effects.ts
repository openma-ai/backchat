import {launchApp,injectSession,injectEvent} from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const a=await launchApp();
try {
 const session=await injectSession(a.page,{sessionId:'appearance-effect-oracle',agentId:'codex-acp'});
 await injectEvent(a.page,{type:'session.prompt',session_id:session,turn_id:'appearance-turn',text:'Original typography'});
 await injectEvent(a.page,{type:'session.event',session_id:session,turn_id:'appearance-turn',event:{sessionUpdate:'agent_message_chunk',content:{type:'text',text:'Original prose with `code`.'}}});
 await injectEvent(a.page,{type:'session.complete',session_id:session,turn_id:'appearance-turn'});
 const rows=[];
 for(const font_size of ['sm','md','lg'])for(const density of ['compact','default','roomy']) {
  await a.page.evaluate(async({font_size,density})=>{const s=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...s.appearance,font_size:font_size as any,density:density as any}})},{font_size,density});
  await a.page.waitForTimeout(60);
  const state=await a.page.evaluate(()=>({languages:navigator.languages,items:['textarea','[data-session-turn-answer=true] .chat-markdown p','[data-session-turn-answer=true] code','.sidebar-grid-row'].map(selector=>{const e=document.querySelector(selector)!;const c=getComputedStyle(e);const r=e.getBoundingClientRect();return{selector,font:c.fontSize,leading:c.lineHeight,height:r.height}})}));
  rows.push({font_size,density,...state});
 }
 await writeFile('../migration/original-appearance-effects.json',JSON.stringify(rows,null,2)+'\n');
 console.log(JSON.stringify(rows));
} finally {await a.cleanup()}
