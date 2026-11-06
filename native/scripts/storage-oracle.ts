// Executes the actual original store, never a reimplementation, to produce the Rust oracle.
import * as original from '../../src/main/sql-store.ts';
import { mkdtempSync, rmSync, writeFileSync, readFileSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parse } from 'smol-toml';
const root=mkdtempSync(join(tmpdir(),'backchat-storage-oracle-'));
const steps:any[]=[];
Date.now=()=>1793928000000;
function clean(v:any):any {
 if(Array.isArray(v))return v.map(clean);
 if(v&&typeof v==='object')return Object.fromEntries(Object.entries(v).map(([k,x])=>[k,['created_at','last_used_at','updated_at','archived_at','ts'].includes(k)&&typeof x==='number'?0:k==='data'&&typeof x==='string'?clean(JSON.parse(x)):clean(x)]));
 return v;
}
function run(method:string,...args:any[]){let result=(original as any)[method](...args);steps.push({method,args,result:clean(result??null)});return result;}
function inspect(){run('listSessionsForSidebar');run('listArchivedSessions');run('listProjects');run('listWorkspaces');}
try{
 original.openSessionDb(join(root,'sessions.db'));
 run('upsertSession',{id:'alpha',agent_id:'codex-acp',cwd:'/project/a',title:'First',acp_session_id:'native-a',additional_directories:['/b','/b','/c']});
 run('upsertSession',{id:'beta',agent_id:'claude-acp',cwd:'/project/b',last_used_at:100,title:'Second'});
 run('getSession','alpha');run('getSession','missing');
 run('renameSession','alpha','  User title  ');run('setSessionTitle','alpha','agent overwrite');
 run('upsertSession',{id:'alpha',agent_id:'codex-acp',cwd:'/project/a',title:'Another',acp_session_id:'',additional_directories:[]});run('getSession','alpha');
 run('setSessionTitleIfEmpty','alpha','nope');run('pinSession','beta',55);inspect();run('archiveSession','beta');inspect();run('unarchiveSession','beta');run('unpinSession','beta');
 run('saveProject',{id:'project',name:' Work ',source_folders:[' /a ','/b','/a','','/c'],primary_folder:'/b'});
 run('saveWorkspace',{id:'workspace',project_id:'project',name:' Branch ',kind:'linked',branch:'experiment',root_dir:'/w',source_directories:['/a'],roots:[{source_dir:'/a',path:'/w'}],worktrees:[],created_by_session_id:'alpha'});
 run('upsertSession',{id:'child',agent_id:'codex-acp',cwd:'/w',project_id:'project',workspace_id:'workspace',parent_session_id:'alpha',fork_kind:'message'});
 run('getSession','child');run('listSessionsForProjectRemoval','project',['workspace']);run('countSessionsForWorkspace','workspace');
 run('saveSideWorkspace',{task_id:'child',state_json:'{"version":1,"tabs":["files"]}'});run('listSideWorkspaces');
 run('savePairGroup',{id:'pair',title:'Pair',workspace_cwd:'/shared',members:[{id:'p1',agent_id:'codex-acp'},{id:'p2',agent_id:'claude-acp',cwd:'/override'}]});run('listPairGroups');inspect();
 run('deleteWorkspace','workspace');run('getSession','child');run('deleteProject','project');run('getSession','child');inspect();
 const event={schema_version:'oma.event.v1',event_id:'e-1',seq:12,type:'agent.message_chunk',session_id:'alpha',turn_id:'t',data:{text:'café canonical 漢字 🦀'}};
 run('appendEvent','alpha','user_prompt',{text:'hello café'});run('appendEvent','alpha','openma_event',event);run('appendEvent','alpha','openma_event',event);run('appendEvent','alpha','agent_thought',{text:'thinking words'});
 run('appendEvent','beta','user_prompt',{text:'other world'});run('appendEventsTx','alpha',[{type:'tool_call',data:{id:'tool'}},{type:'agent_message',data:{text:'answer done'}}]);
 run('appendEvent','alpha','user_prompt',{text:'another turn'});for(let i=0;i<5;i++)run('appendEvent','alpha','agent_message',{text:`chunk ${i}`});
 run('loadHistory','alpha');for(const limit of [1,2,3,5,20])run('loadHistoryPage','alpha',{limit});run('loadHistoryPage','alpha',{limit:2,before_seq:8});run('latestOpenMAEventSequence','alpha');run('latestOpenMAEventSequence','beta');
 for(const term of ['cafe','canonical','thinking','chunk','hello café','"','nonexistent'])run('searchMessages',term,20);
 run('archiveSession','alpha');run('searchMessages','canonical',20);run('deleteSession','alpha');run('loadHistory','alpha');run('searchMessages','canonical',20);run('listSideWorkspaces');
 original.closeSessionDb();original.openSessionDb(join(root,'sessions.db'));run('listSessionsForSidebar');run('listPairGroups');original.closeSessionDb();
 writeFileSync(new URL('../crates/backchat-core/tests/fixtures/storage-oracle.json',import.meta.url),JSON.stringify({source:'src/main/sql-store.ts (original)',steps},null,2)+'\n');
 console.log(`Generated ${steps.length} storage oracle actions from original TypeScript`);
}finally{original.closeSessionDb();rmSync(root,{recursive:true,force:true});}
