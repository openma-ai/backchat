import {launchApp,injectSession,injectEvent} from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const a=await launchApp({language:'en'});const records:any[]=[];
try {
 await a.app.evaluate(({ipcMain,BrowserWindow})=>{BrowserWindow.getAllWindows()[0].setSize(1280,820);(globalThis as any).__queueActions=[];ipcMain.removeHandler('session:updatePromptQueue');ipcMain.handle('session:updatePromptQueue',(_e,p)=>{(globalThis as any).__queueActions.push(p);});});
 const id=await injectSession(a.page,{agentId:'claude-acp',supportsSteering:true,sessionId:'queue-original'});
 await injectEvent(a.page,{type:'session.queue_update',session_id:id,mode:'single',active_turn_id:'running',queued:[{turn_id:'a',text:'First queued 中文 🚀',created_at:1},{turn_id:'b',text:'Second queued message',created_at:2},{turn_id:'c',text:'Third queued message',created_at:3}]});
 const capture=async(name:string)=>{await a.page.waitForTimeout(80);records.push({name,...await a.page.locator('[data-composer-progress]').evaluate(el=>({bounds:el.getBoundingClientRect().toJSON(),rows:[...el.querySelectorAll('[data-queued-turn-id]')].map(row=>({id:row.getAttribute('data-queued-turn-id'),bounds:row.getBoundingClientRect().toJSON(),style:{gap:getComputedStyle(row).gap,padding:getComputedStyle(row).padding,fontSize:getComputedStyle(row).fontSize},buttons:[...row.querySelectorAll('button')].map(b=>({label:b.getAttribute('aria-label')??b.textContent,disabled:b.disabled,text:b.textContent,bounds:b.getBoundingClientRect().toJSON(),radius:getComputedStyle(b).borderRadius})),inputs:[...row.querySelectorAll('input')].map(i=>({label:i.getAttribute('aria-label'),value:i.value,focused:document.activeElement===i,bounds:i.getBoundingClientRect().toJSON(),fontSize:getComputedStyle(i).fontSize,lineHeight:getComputedStyle(i).lineHeight}))})),active:{tag:document.activeElement?.tagName,label:document.activeElement?.getAttribute('aria-label'),text:document.activeElement?.textContent}}))});};
 await capture('resting');
 await a.page.getByRole('button',{name:'Edit queued message 1',exact:true}).click();await capture('first-editor');
 await a.page.getByRole('button',{name:'Edit queued message 2',exact:true}).click();await capture('independent-editors');
 await a.page.keyboard.press('Escape');await capture('escape');
 await a.page.locator('[data-queued-turn-id=c]').getByText('Third queued message').click();await capture('blur');
 const input=a.page.getByRole('textbox',{name:'Queued message 1',exact:true});await input.fill('   ');await capture('empty-save-disabled');
 await input.fill('  Edited 中文 🚀  ');await input.press('Enter');await capture('enter-commits');
 await a.page.getByRole('textbox',{name:'Queued message 2',exact:true}).fill('Second edit');await a.page.locator('[data-queued-turn-id=b]').getByRole('button',{name:'Save',exact:true}).click();await capture('save-commits');
 await a.page.getByRole('button',{name:'Move queued message 2 up',exact:true}).click();await a.page.getByRole('button',{name:'Steer queued message 3',exact:true}).click();await a.page.getByRole('button',{name:'Remove queued message 1',exact:true}).click();
 const actions=await a.app.evaluate(()=>(globalThis as any).__queueActions);
 await writeFile('../migration/original-queue-ui.json',JSON.stringify({records,actions},null,2));await a.page.screenshot({path:'../validation/original-queue-ui.png'});console.log({states:records.length,actions});
} finally {await a.cleanup();}
