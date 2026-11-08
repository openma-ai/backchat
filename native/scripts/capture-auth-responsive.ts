import{launchApp}from'../../e2e/helpers';import{TestBridge}from'../../e2e/test-bridge';import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'});const rows:any[]=[];
try{
await a.app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].setSize(1280,820));
 await a.page.evaluate(()=>{document.querySelectorAll('style').forEach(el=>{if(el.textContent?.includes('animation-duration: 0s'))el.remove()});(globalThis as any).__name=(fn:any)=>fn;});
 await new TestBridge(a.page).setAgentSetupFixture({agents:[{id:'codex-acp',label:'Codex',command:'fixture',detected:true,available:true,installed:true,auth:{status:'needs-auth',message:'Authentication required',methods:[{id:'browser',name:'Browser sign in',type:'agent'},{id:'env',name:'API key',type:'env_var',vars:[{name:'KEY',secret:true}]}]}}]});await a.page.getByRole('link',{name:'Settings',exact:true}).click();await a.page.getByRole('link',{name:'Agents',exact:true}).click();
 for(const zoom of[1,1.15,1.5]){
 const theme='dark';await a.app.evaluate(({BrowserWindow},zoom)=>{const w=BrowserWindow.getAllWindows()[0];w.setSize(720,480);w.webContents.setZoomFactor(zoom)},zoom);
 await a.page.evaluate(async theme=>{const current=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...current.appearance,theme}})},theme);
 await a.page.getByRole('button',{name:/Sign in to Codex|Configure Codex credentials/}).click();await a.page.locator('[data-auth-method=env]').click();await a.page.waitForTimeout(200);
 rows.push({theme,zoom,viewport:await a.page.evaluate(()=>({width:innerWidth,height:innerHeight})),items:await a.page.evaluate(()=>[...document.querySelectorAll('[data-auth-setup-dialog],[data-auth-setup-dialog] *')].map(el=>{const s=getComputedStyle(el);return{tag:el.tagName,role:el.getAttribute('role'),field:el.getAttribute('data-auth-field'),slot:el.getAttribute('data-slot'),text:el.children.length?'':el.textContent,class:el.className,bounds:el.getBoundingClientRect().toJSON(),fontSize:s.fontSize,lineHeight:s.lineHeight,display:s.display,gridTemplateRows:s.gridTemplateRows,gap:s.gap,padding:s.padding,overflow:s.overflow,flexShrink:s.flexShrink}}))});
 await a.page.screenshot({path:`../validation/original-auth-responsive-${zoom}.png`});
 const focusRows=[];for(const key of['Tab','Tab','Tab','Shift+Tab']){await a.page.keyboard.press(key);await a.page.waitForTimeout(80);focusRows.push(await a.page.evaluate(()=>{const e=document.activeElement!,d=document.querySelector('[data-auth-setup-dialog]')!;return{key:e.getAttribute('data-auth-field')??e.textContent,tag:e.tagName,bounds:e.getBoundingClientRect().toJSON(),dialog:d.getBoundingClientRect().toJSON(),scroll:d.scrollTop}}))};(rows[rows.length-1]as any).focus=focusRows;
 await a.page.keyboard.press('Escape');
 }
 await writeFile('../migration/original-auth-responsive.json',JSON.stringify(rows,null,2));console.log(JSON.stringify(rows));
}finally{await a.cleanup()}
