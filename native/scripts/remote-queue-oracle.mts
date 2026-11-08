import { OpenmaAccount } from '../../src/main/openma-account.ts';
import { OpenmaTasks } from '../../src/main/openma-tasks.ts';
import { OpenmaTaskStore } from '../../src/main/openma-task-store.ts';
import { projectOpenmaTask } from '../../src/renderer/src/lib/openma-task-projection.ts';
import { mkdtempSync,writeFileSync,rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
const now=1793928000000;Date.now=()=>now;
const directory=mkdtempSync(join(tmpdir(),'remote-queue-oracle-'));
const credentials={version:2,base_url:'http://127.0.0.1:12345',user:{id:'user',name:'Fixture',email:''},active_tenant_id:'cursor',tenants:{cursor:{name:'Cursor',provider:'cursor-cloud',base_url:'http://127.0.0.1:12345',user_id:'user',token:'fixture-key',key_id:'key',created_at:'2026-01-01T00:00:00Z'}}};
writeFileSync(join(directory,'account.json'),JSON.stringify(credentials));
const account=new OpenmaAccount({directory});await account.restore();
let requests=0;
const tasks=new OpenmaTasks({directory,account,catalog:async()=>({runners:[],cloudAgents:[],environments:[]}),fetchImpl:async()=>{requests++;throw Error('Queue editing must not send while running')}});
const store=new OpenmaTaskStore(join(directory,'tasks.db'));
const task={baseUrl:credentials.base_url,userId:'user',workspaceId:'cursor',id:'queue-fixture',sessionId:'remote-queue',provider:'cursor-cloud',title:'Queue fixture',status:'running',createdAt:now,updatedAt:now,afterSeq:0,target:{kind:'cloud',agentId:'composer-2',environmentId:'cloud',runtimeId:null},cursor:{repoUrl:'https://github.com/demo/app',startingRef:'main'}};
store.save(task as any);
const seeds=[{id:'accepted',state:'accepted',event:{id:'accepted',type:'user.message',content:'Already accepted'}},{id:'uncertain',state:'uncertain',event:{id:'uncertain',type:'user.message',content:'Uncertain delivery'}},{id:'interrupt',state:'pending',event:{id:'interrupt',type:'user.interrupt'}}];
for(const op of seeds){store.beginOperation(task.id,op.id,op.event);if(op.state!=='pending')store.settleOperation(task.id,op.id,op.state as any);}
const steps:any[]=[];
async function call(method:string,args:any[]){let result:any=null,error;try{result=await(tasks as any)[method](...args)??null}catch(e){error=(e as Error).message}const snapshot=tasks.snapshot(task.id);steps.push({method,args,...(error?{error}:{result}),operations:snapshot.operations,queue:projectOpenmaTask(snapshot).row.queuedPrompts??[],requests});}
try{
 for(const [id,text] of [['first','First'],['second','Second 中文'],['third','Third']])await call('send',[task.id,id,text]);
 await call('updatePromptQueue',[{session_id:task.id,action:'reorder',turn_ids:['third','first','second']}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'update',turn_id:'second',text:'  Edited 🦀 中文  '}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'update',turn_id:'first',text:'  '}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'update',turn_id:'missing',text:'Missing'}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'update',turn_id:'accepted',text:'Must not replace'}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'steer',turn_id:'first'}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'remove',turn_id:'first'}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'remove',turn_id:'accepted'}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'reorder',turn_ids:['second','third']}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'clear'}]);
 await call('updatePromptQueue',[{session_id:task.id,action:'clear'}]);
 writeFileSync('source/native/crates/backchat-core/tests/fixtures/remote-queue-oracle.json',JSON.stringify({source:'Original OpenmaTasks + projectOpenmaTask; running Cursor queue never dispatches HTTP',now,credentials,task,seeds,steps},null,2)+'\n');console.log('Captured '+steps.length+' original queue actions');
}finally{tasks.close();store.close();rmSync(directory,{recursive:true,force:true});}
