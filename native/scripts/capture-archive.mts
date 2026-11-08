import {readFile,writeFile} from 'node:fs/promises';
import ts from 'typescript';
import{QueryClient}from '@tanstack/react-query';
import {liveSchedulesForSessions,scheduleArchiveCopyKind,formatListedTaskNames} from '../../src/renderer/src/lib/scheduled-task-presentation.ts';
const text=await readFile('src/renderer/src/components/shell/ArchiveScheduledChatDialog.tsx','utf8');
const ast=ts.createSourceFile('archive.tsx',text,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
const fn=ast.statements.find(n=>ts.isFunctionDeclaration(n)&&n.name?.text==='useArchiveSessions')!;
const code=ts.transpileModule(ts.createPrinter().printNode(ts.EmitHint.Unspecified,fn,ast).replace(/^export /,''),{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.None}}).outputText;
const schedules= ['active','paused','completed','failed'].map((status,i)=>({id:'schedule-'+i,name:['Morning 中文','Paused 🦀','Finished','Failed retry'][i],status,sourceSessionId:i%2?'b':'a',prompt:'fixture',trigger:{type:'interval',everyMs:60000},target:'current_task',notificationPolicy:'always',agentId:'fixture',cwd:'/fixture',createdAt:1,updatedAt:1,nextRunAt:null,lastRunAt:null}));
const model=[];for(const locale of ['en','zh-CN','zh-Hant'])for(const ids of [[],['a'],['b'],['a','b'],['a','a'],['missing']])for(const rows of [[],schedules,schedules.filter(s=>s.status==='completed')]) {
 const live=liveSchedulesForSessions(rows as any,ids);model.push({locale,ids,schedules:rows,expected:{names:live.map(s=>s.name),kind:scheduleArchiveCopyKind(ids.length,live.length),listed:formatListedTaskNames(live.map(s=>s.name),locale)}});
}
const scenarios=[];
for(const config of [
 {name:'empty',ids:[],fresh:schedules,cached:[]},
 {name:'ordinary-direct-sequential',ids:['a','b','a'],fresh:[],cached:schedules},
 {name:'completed-only-direct',ids:['a'],fresh:schedules.filter(s=>s.status==='completed'),cached:[]},
 {name:'active-paused-failed-confirm',ids:['a','b'],fresh:schedules,cached:[],action:'confirm'},
 {name:'fresh-probe-replaces-cache',ids:['a'],fresh:schedules,cached:[],action:'cancel'},
 {name:'probe-failure-cached-confirm',ids:['a','b'],fresh:[],cached:schedules,probeError:true,action:'confirm'},
 {name:'probe-failure-empty-cache-direct',ids:['a'],fresh:[],cached:[],probeError:true},
 {name:'partial-commit-failure-retains-pending',ids:['a','b'],fresh:schedules,cached:[],action:'confirm',failId:'b'},
 {name:'direct-failure-no-navigation',ids:['a','b'],fresh:[],cached:[],failId:'a'},
] as any[]) {
 let pending:any=null,after=0,probes=0,invalidations=0;const archives:string[]=[],errors:string[]=[];
 const factory=new Function('useState','useQueryClient','sessionStore','toast','liveSchedulesForSessions','SCHEDULES_QUERY_KEY',code+';return useArchiveSessions;');
 const hook=factory(()=>[pending,(value:any)=>pending=value],()=>({getQueryData:()=>config.cached,fetchQuery:async()=>{probes++;if(config.probeError)throw Error('probe failed');return config.fresh;},invalidateQueries:()=>{invalidations++;}}),{archive:async(id:string)=>{archives.push(id);if(config.failId===id)throw Error('archive failed '+id);}}, {error:(s:string)=>errors.push(s)},liveSchedulesForSessions,['schedules']);
 const snap=()=>({pending:pending?{sessionIds:pending.sessionIds,taskNames:pending.taskNames}:null,after,probes,invalidations,archives:[...archives],errors:[...errors]});
 await hook().requestArchive(config.ids,()=>after++);const requested=snap();if(config.action==='confirm'){hook().confirmArchive();await new Promise(resolve=>setImmediate(resolve));}if(config.action==='cancel')hook().cancelArchive();scenarios.push({config,requested,expected:snap()});
}
const cache=[];for(const age of [null,0,4000,59999,60000,60001,120000]){const client=new QueryClient({defaultOptions:{queries:{staleTime:60000,retry:false}}});if(age!==null)client.setQueryData(['schedules'],['cached'],{updatedAt:Date.now()-age});let probes=0;const data=await client.fetchQuery({queryKey:['schedules'],queryFn:async()=>{probes++;return ['fresh']}});cache.push({age,probes,data});client.clear();}
await writeFile('native/fixtures/archive.json',JSON.stringify({model,scenarios,cache},null,2)+'\n');console.log(JSON.stringify({model:model.length,scenarios:scenarios.length}));
