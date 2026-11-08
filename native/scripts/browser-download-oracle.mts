import{readFileSync,writeFileSync}from'node:fs';import{basename,join}from'node:path';
const source=readFileSync(new URL('../../src/main/browser-data-broker.ts',import.meta.url),'utf8');
const safeBody=source.match(/function safeFileName\([^]*?\): string \{([^]*?)\n\}/)![1];
const preferredBody=source.match(/async function preferredDownloadPath\([^]*?\): Promise<string> \{([^]*?)\n\}/)![1];
const safeFileName=new Function('basename','raw','fallback',safeBody).bind(null,basename);
const AsyncFunction=Object.getPrototypeOf(async function(){}).constructor;const result:any[]=[];
for(const configured of [null,'','   ','\ufeff /tmp/downloads/ \n','relative/../downloads','/tmp/a//../b','/','  ./files  '])for(const name of ['', '.', '..', 'file.txt','a/b.txt','/a/b/','报告 🙂.pdf','..\\escape\\file.exe','../../thing','a    b.zip','🧪','archive.tar.gz']){
 const dirs:string[]=[];const f=new AsyncFunction('settingsStore','app','mkdir','join','Date','randomUUID','safeFileName','fileName',preferredBody);const path=await f({get:()=>({browser:{download_path:configured}})},{getPath:()=>'/fixture/Downloads'},async(d:string)=>dirs.push(d),join,{now:()=>123456},()=> '12345678-aaaa-bbbb-cccc-123456789012',safeFileName,name);result.push({configured,name,directory:dirs[0],path});
}
writeFileSync(new URL('../crates/backchat-core/tests/fixtures/browser-download-oracle.json',import.meta.url),JSON.stringify(result));console.log(result.length);
