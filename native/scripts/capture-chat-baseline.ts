import { launchApp,reloadRenderer,waitForRunnableHarness } from '../../e2e/helpers';
import { resolve } from 'node:path';
import { writeFile } from 'node:fs/promises';
const a=await launchApp();
try {
 await a.app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].setSize(1280,820));
 await a.page.evaluate(async({node,fixture})=>{const c=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...c.appearance,theme:'dark'},default:{...c.default,agent_id:'cursor'},agents:[{id:'cursor',enabled:true,command_override:node,args_override:[fixture],env:[{name:'BACKCHAT_FAKE_CURSOR',value:'1'}]}]})},{node:process.execPath,fixture:resolve('e2e/fixtures/fake-acp-agent.mjs')});
 await reloadRenderer(a.page);await waitForRunnableHarness(a.page);
 const input=a.page.locator('.new-chat-page textarea').last();await input.fill('你好，验证原生输入');await input.press('Enter');
 await a.page.getByText('Fake response saved for 你好，验证原生输入.',{exact:true}).waitFor({timeout:30000});
 await a.page.screenshot({path:'../validation/original-chat-simple.png'});
 const metrics=await a.page.evaluate(()=>Array.from(document.querySelectorAll('[data-chat-surface="main"] *')).filter(e=>{const r=e.getBoundingClientRect();return r.width>0&&r.height>0&&(/turn|message|prose|response|markdown|assistant|user/.test(e.className?.toString()||'')||e.getAttribute('data-role'))}).map(e=>{const r=e.getBoundingClientRect(),c=getComputedStyle(e);return{tag:e.tagName,class:e.className,text:e.textContent?.slice(0,150),rect:{x:r.x,y:r.y,width:r.width,height:r.height},css:{display:c.display,padding:c.padding,margin:c.margin,gap:c.gap,fontSize:c.fontSize,fontWeight:c.fontWeight,lineHeight:c.lineHeight,color:c.color,background:c.background,borderRadius:c.borderRadius}}}));
 await writeFile('../migration/chat-layout-baseline.json',JSON.stringify(metrics,null,2));
 await a.page.evaluate(async()=>{const rows=await window.backchat.sessionsList();const id=rows.find(x=>x.title==='你好，验证原生输入')!.id;await window.backchat.sessionSetConfigOption({session_id:id,config_id:'mode',value:'agent'})});
 const chat=a.page.locator('[data-chat-surface="main"] textarea').last();await chat.fill('cursor-direct-edit');await chat.press('Enter');await a.page.getByText('edited',{exact:true}).waitFor({timeout:30000});await a.page.screenshot({path:'../validation/original-chat-tool.png'});
 await writeFile('../migration/chat-dom.html',await a.page.locator('[data-chat-surface="main"]').evaluate(e=>e.outerHTML));
}finally{await a.cleanup()}
