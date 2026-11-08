import{launchApp,injectSession,injectEvent}from'../../e2e/helpers';import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'}),rows:any[]=[];
try{
 await a.app.evaluate(({BrowserWindow,ipcMain})=>{BrowserWindow.getAllWindows()[0].setSize(1280,820);ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}));});
 await a.page.evaluate(()=>{document.querySelectorAll('style').forEach(el=>{if(el.textContent?.includes('animation-duration: 0s'))el.remove()});(globalThis as any).__name=(fn:any)=>fn;});
 const id=await injectSession(a.page,{sessionId:'menu-zoom',externalClient:'Cursor'});await injectEvent(a.page,{type:'session.ready',session_id:id,acp_session_id:'menu-zoom-acp',agent_id:'claude-acp',config_options:[],supports_session_close:true,external_client:'Cursor'});await injectEvent(a.page,{type:'session.event',session_id:id,turn_id:'',event:{sessionUpdate:'session_info_update',title:'**Bold** [title](https://example.com) 中文🙂'}});
 for(const theme of ['dark','light'])for(const zoom of[0.85,1,1.15,1.3,1.5]){
  await a.app.evaluate(({BrowserWindow},zoom)=>BrowserWindow.getAllWindows()[0].webContents.setZoomFactor(zoom),zoom);await a.page.evaluate(async theme=>{const current=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...current.appearance,theme}})},theme);await a.page.waitForTimeout(100);
  await a.page.getByRole('button',{name:'Task actions',exact:true}).click();await a.page.waitForTimeout(100);
  const value=await a.page.evaluate(()=>{const panel=document.querySelector('[data-slot=dropdown-menu-content]')!;return{trigger:document.querySelector('[aria-label="Task actions"]')!.getBoundingClientRect().toJSON(),menu:[panel,...panel.children].map(e=>{const s=getComputedStyle(e);return{role:e.getAttribute('role'),text:e.textContent,bounds:e.getBoundingClientRect().toJSON(),background:s.backgroundColor,color:s.color,font:s.font,border:s.border,shadow:s.boxShadow,animation:s.animationName}})}});
  const capture=await a.app.evaluate(async({BrowserWindow})=>{const image=await BrowserWindow.getAllWindows()[0].webContents.capturePage();return{size:image.getSize(),png:image.toPNG().toString('base64')}});await writeFile(`../validation/original-menu-native-${theme}-${zoom}.png`,Buffer.from(capture.png,'base64'));rows.push({theme,zoom,captureSize:capture.size,...value});await a.page.keyboard.press('Escape');
 }
 await writeFile('../migration/original-menu-zoom.json',JSON.stringify(rows,null,2));console.log('Captured ten actual source theme/zoom menu surfaces, bounds and no-motion lifecycle.');
}finally{await a.cleanup()}
