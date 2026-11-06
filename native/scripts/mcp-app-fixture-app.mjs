import {App} from '@modelcontextprotocol/ext-apps';
(async()=>{
const app=new App({name:'Backchat integration fixture',version:'1.0.0'},{availableDisplayModes:['inline','fullscreen','pip']});
const show=(id,value)=>document.getElementById(id).textContent=typeof value==='string'?value:JSON.stringify(value);
app.ontoolinput=({arguments:args})=>{show('input',args);if(args.__testActions){document.getElementById('queue').click();document.getElementById('pip').click();}};
app.ontoolresult=result=>show('result',result);
app.onhostcontextchanged=context=>show('context',context);
app.onteardown=async()=>{show('teardown','acknowledged');app.sendLog({level:'info',data:{teardown:'acknowledged'}});return{}};
await app.connect();
show('initialized',app.getHostContext());
try{parent.document;show('isolation','FAILED')}catch{show('isolation','sandboxed')}
show('binding',typeof window.__backchatMcpPost);
show('call',await app.callServerTool({name:'show_sales',arguments:{region:'from-app'}}));app.sendLog({level:'info',data:{proof:Object.fromEntries([...document.querySelectorAll('div[id]')].map(n=>[n.id,n.textContent]))}});
document.getElementById('queue').onclick=async()=>show('queued',await app.sendMessage({role:'user',content:[{type:'text',text:'Message from real MCP app'}]}));
document.getElementById('pip').onclick=async()=>show('mode',await app.requestDisplayMode({mode:'pip'}));
document.getElementById('link').onclick=async()=>show('opened',await app.openLink({url:'https://example.invalid/app'}));

})().catch(error=>document.body.append(String(error)));
