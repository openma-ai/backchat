import{launchApp,injectSession,injectEvent}from'../../e2e/helpers';import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'});const rows:any[]=[];
try{
await a.app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].setSize(1280,820));
await a.app.evaluate(({ipcMain})=>{ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}));});await a.page.evaluate(()=>{document.querySelectorAll('style').forEach(el=>{if(el.textContent?.includes('animation-duration: 0s'))el.remove()});(globalThis as any).__name=(fn:any)=>fn;});
const id=await injectSession(a.page,{sessionId:'dialog-focus-source'});await injectEvent(a.page,{type:'session.ready',session_id:id,acp_session_id:'dialog-focus-acp',agent_id:'claude-acp',config_options:[]});
for(const theme of['light','dark']){
 await a.page.evaluate(async theme=>{const current=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...current.appearance,theme}})},theme);await a.page.waitForTimeout(100);
 await a.page.getByRole('button',{name:'Task actions',exact:true}).click();await a.page.getByRole('menuitem',{name:'Rename',exact:true}).click();
 const snap=async(name:string)=>{await a.page.waitForTimeout(200);const value=await a.page.evaluate(()=>{const dialog=document.querySelector('[data-slot=dialog-content]')!;return[dialog,...dialog.querySelectorAll('input,button')].map(el=>{const s=getComputedStyle(el);return{tag:el.tagName,slot:el.getAttribute('data-slot'),label:el.getAttribute('aria-label'),text:el.textContent,focused:el===document.activeElement,focusVisible:el.matches(':focus-visible'),bounds:el.getBoundingClientRect().toJSON(),style:{outline:s.outline,outlineOffset:s.outlineOffset,boxShadow:s.boxShadow,border:s.border,borderRadius:s.borderRadius,background:s.backgroundColor,color:s.color,ring:s.getPropertyValue('--ring'),ringColor:s.getPropertyValue('--tw-ring-color'),ringShadow:s.getPropertyValue('--tw-ring-shadow'),padding:s.padding}}})});rows.push({theme,name,value});await a.page.screenshot({path:`../validation/original-dialog-focus-${theme}-${name}.png`});};
 await snap('auto-focus');await a.page.getByRole('textbox',{name:'Rename',exact:true}).click();await snap('pointer-input');for(const name of['cancel','save','close']){await a.page.keyboard.press('Tab');await snap('tab-'+name)}await a.page.screenshot({path:'../validation/original-dialog-focus-'+theme+'.png'});await a.page.keyboard.press('Escape');
}
await writeFile('../migration/original-dialog-focus.json',JSON.stringify(rows,null,2));console.log(JSON.stringify(rows.map(r=>({theme:r.theme,name:r.name,focused:r.value.find((v:any)=>v.focused)}))));
}finally{await a.cleanup()}
