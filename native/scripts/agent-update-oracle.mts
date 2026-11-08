import{isStrictlyNewerVersion,npmPackageNameFromSpec,usesOpenMaNpmLatestSource,readAcpHarnessInstallState}from'../../../common-source/published/dist/acp-harnesses/install-state.js';
import{mkdir,writeFile,rm,mkdtemp,readFile}from'node:fs/promises';import{tmpdir}from'node:os';import{join}from'node:path';
const cases:any[]=[];const versions=['','1.0.0','v1.2.3',' 2.0.0 ','1.0.0-alpha','1.0.0-alpha.1','1.0.0-beta.01','1.0.0-beta.1','1.0.0+build','01.0.0','9007199254740992.0.0','9007199254740991.0.0','2.0','1.0.0-000','1.0.0-0'];for(const a of versions)for(const b of versions)cases.push({kind:'version',a,b,expected:isStrictlyNewerVersion(a,b)});
for(const spec of ['@test/name','@test/name@1.2.3','name@latest','@weird','name','name@1@2','@test/name@','@'])cases.push({kind:'package',spec,expected:npmPackageNameFromSpec(spec)});
const temp=await mkdtemp(join(tmpdir(),'backchat-update-oracle-'));
for(const source of [undefined,'registry','adapter'])for(const installed of [false,true])for(const metadataVersion of [undefined,'1.0.0','3.0.0'])for(const npmVersion of [undefined,'1.5.0']){
 const root=join(temp,String(cases.length));const entry:any={id:'fixture',label:'Fixture',registryId:'fixture',spec:{command:'fixture-acp'},version:'2.0.0',registryDistribution:{npx:{package:'@test/fixture@2.0.0'}},...(source?{installSource:source}:{})};const files:any={};
 if(installed)files['acp/bin/fixture-acp']="#!/bin/sh\nexec '$ROOT/acp/registry/fixture/v_live/node_modules/.bin/fixture' \"$@\"\n";
 if(metadataVersion)files['acp/registry/fixture/install.json']=JSON.stringify({source:'registry',registryId:'fixture',shimName:'fixture-acp',version:metadataVersion});
 if(npmVersion)files['acp/registry/fixture/v_live/node_modules/@test/fixture/package.json']=JSON.stringify({version:npmVersion});
 for(const[p,text]of Object.entries(files)){await mkdir(join(root,p,'..'),{recursive:true});await writeFile(join(root,p),(text as string).replaceAll('$ROOT',root));}
 const expected=await readAcpHarnessInstallState({entry,binDir:join(root,'acp/bin'),installRoot:join(root,'acp'),fetchImpl:async()=>{throw Error('unexpected network')}});cases.push({kind:'state',entry,files,expected});
}

const control=await readFile(new URL('../../src/renderer/src/components/shell/AgentUpdateControl.tsx',import.meta.url),'utf8');
const classify=new Function('error','diskSpaceMessage','npmMissingMessage','timeoutMessage','fallbackMessage','return '+control.slice(control.indexOf('export function AgentUpdateError')).match(/const message = ([\s\S]*?);\n/)![1]);
for(const error of ['', 'ENOSPC','no space left on device','INSUFFICIENT SPACE','spawn npm ENOENT','npm command not found','command not found: npm','npm\nnot found','SIGTERM','time out','timed out','ETIMEDOUT','ETIMEDOUT npm not found','ENOSPC SIGTERM','HTTP 500','spawn uvx ENOENT','request timeout','enoent','NPM was not found','npmError: not found','command not found\nnpm','Install stopped','Insufficient disk space','no space left on device: npm not found'])cases.push({kind:'error',error,expected:classify(error,'disk','npm','timeout','other')});
await rm(temp,{recursive:true,force:true});await writeFile(new URL('../crates/backchat-core/tests/fixtures/agent-update-oracle.json',import.meta.url),JSON.stringify(cases));console.log(cases.length);
