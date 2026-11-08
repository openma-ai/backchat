import {launchApp} from '../../e2e/helpers.ts';
import {TestBridge} from '../../e2e/test-bridge.ts';
import {writeFile,mkdir} from 'node:fs/promises';
import {resolve} from 'node:path';
const target=resolve('../validation/auth-ax');await mkdir(target,{recursive:true});const {page,cleanup}=await launchApp({language:'en'});
try{
 const cdp=await page.context().newCDPSession(page);
 let before:any;

 await page.setViewportSize({width:1280,height:820});
 await page.evaluate(async()=>{const current=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...current.appearance,theme:'dark'}});});
 const methods=[{id:'browser',name:'Fixture browser',description:'Local test sign-in; no account or network.',type:'agent'},{id:'api-a',name:'Provider A',type:'agent',form:'fields',vars:[{name:'api-key',label:'API key',secret:true}]},{id:'api-b',name:'Provider B',type:'agent',form:'fields',vars:[{name:'api-key',label:'API key',secret:true}]},{id:'env',name:'Local environment',type:'env_var',vars:[{name:'FIXTURE_TOKEN'}]},{id:'gateway',name:'Custom gateway',type:'agent',form:'fields',vars:[{name:'baseUrl',label:'Base URL'},{name:'api-key',label:'API key',secret:true},{name:'providerName',label:'Provider',optional:true}]}];
 await new TestBridge(page).setAgentSetupFixture({agents:[{id:'codex-acp',label:'Codex',command:'fixture',detected:true,available:true,installed:true,auth:{status:'needs-auth',message:'Authentication required',methods}}]});
 await page.getByRole('link',{name:'Settings',exact:true}).click();await page.getByRole('link',{name:'Agents',exact:true}).click();before=await cdp.send('Accessibility.getFullAXTree');await page.getByRole('button',{name:'Sign in to Codex',exact:true}).click();await page.locator('[data-auth-setup-dialog]').waitFor();await page.waitForTimeout(150);
 const after=await cdp.send('Accessibility.getFullAXTree');
 const dom=await page.evaluate(()=>{const e=document.querySelector('[data-auth-setup-dialog]')!;return{role:e.getAttribute('role'),modal:e.getAttribute('aria-modal'),labelledBy:e.getAttribute('aria-labelledby'),describedBy:e.getAttribute('aria-describedby'),title:document.querySelector('[data-slot="dialog-title"]')?.textContent,description:document.querySelector('[data-slot="dialog-description"]')?.textContent,hidden:[...document.querySelectorAll('[aria-hidden="true"]')].map(e=>({id:e.id,tag:e.tagName,slot:e.getAttribute('data-slot')})),active:{tag:document.activeElement?.tagName,role:document.activeElement?.getAttribute('role')}}});
 await page.keyboard.press('Escape');await page.locator('[data-auth-setup-dialog]').waitFor({state:'hidden'});
 const restored=await cdp.send('Accessibility.getFullAXTree');const focus=await page.evaluate(()=>({text:document.activeElement?.textContent,label:document.activeElement?.getAttribute('aria-label'),role:document.activeElement?.getAttribute('role')}));
 await writeFile(resolve(target,'original-accessibility.json'),JSON.stringify({before,after,dom,restored,focus},null,2));console.log(JSON.stringify({dom,focus}));
}finally{await cleanup();}
