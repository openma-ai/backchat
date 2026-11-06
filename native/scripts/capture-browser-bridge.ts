import {createChromeExtensionHttpBridge} from '../../src/main/browser-extension-http-bridge.js';
import {writeFile} from 'node:fs/promises';
const server=await createChromeExtensionHttpBridge({preferredPort:0,commandTimeoutMs:120,commandLongPollMs:70});
const rows:any[]=[];const commands=new Map<string,Promise<any>>();
async function req(method:string,path:string,body?:any){const response=await fetch(server.url+path,{method,...(body===undefined?{}:{body:JSON.stringify(body),headers:{'content-type':'application/json'}})});const text=await response.text();let result:any=text;try{result=JSON.parse(text)}catch{}return {status:response.status,body:result,cors:response.headers.get('access-control-allow-origin'),privateNetwork:response.headers.get('access-control-allow-private-network')}}
async function step(op:string,input:any,run:()=>any){const result=await run();rows.push({op,input,result});return result}
async function request(method:string,path:string,body?:any){return step('request',{method,path,...(body===undefined?{}:{body})},()=>req(method,path,body))}
function send(id:string,type:string){const input={id,type};commands.set(id,server.bridge.sendCommand(input).then(result=>({ok:true,result}),error=>({ok:false,error:error.message})));rows.push({op:'send',input});}
async function wait(id:string){return step('wait',{id},()=>commands.get(id))}
function health(){let result:any={...server.bridge.health};for(const key of ['lastConnectedAt','lastCommandAt'])if(result[key])result[key]='<timestamp>';rows.push({op:'health',result});}
try{
 health();send('before','tabs.list');await wait('before');health();
 await request('OPTIONS','/register');await request('GET','/commands/next?instanceId=a');await request('GET','/missing');
 for(const body of [null,[],{}, {extensionId:'x'},{extensionId:'x',extensionVersion:'1'}])await request('POST','/register',body);
 await request('POST','/register',{extensionId:'x',extensionVersion:'1',instanceId:'a',profileName:'Default',ignored:'dropped'});health();rows.push({op:'registration',result:server.bridge.registration});
 await request('GET','/commands/next?instanceId=wrong');await request('GET','/commands/next?instanceId=a');
 send('one','tabs.list');health();await request('GET','/commands/next?instanceId=a');
 await request('POST','/commands/result',{instanceId:'wrong',id:'one',ok:true,result:[]});
 await request('POST','/commands/result',{instanceId:'a',id:'missing',ok:true,result:[]});
 await request('POST','/commands/result',{instanceId:'a',id:'one',ok:true,result:[{id:'7',title:'页面',url:'http://localhost/'}]});await wait('one');health();
 send('two','tab.goto');await request('GET','/commands/next?instanceId=a');await request('POST','/commands/result',{instanceId:'a',id:'two',ok:false,error:'blocked'});await wait('two');health();
 send('three','tab.screenshot');await wait('three');health();
 await writeFile('native/fixtures/browser-bridge.json',JSON.stringify(rows,null,2)+'\n');console.log(rows.length+' original HTTP bridge actions captured');
}finally{await server.close()}
