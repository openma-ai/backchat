import {bindBrowserWebviewEvents} from '../../src/renderer/src/lib/browser-webview-events.ts';
import {recordBrowserVisit,updateBrowserVisitMeta,clearBrowserHistory} from '../../src/renderer/src/lib/browser-history.ts';
import {writeFileSync}from'node:fs';
let store='[]';(globalThis as any).localStorage={getItem:()=>store,setItem:(_k:any,v:any)=>store=v};
const cases:any[]=[];
for(const title of [undefined,'','  ','\ufeff 标题 🙂\n','\u0085Keep',' New'])for(const favicon of [undefined,'','data:image/png,valid','x'.repeat(8192),'x'.repeat(8193),'🙂'.repeat(4096),'🙂'.repeat(4097)]){
 clearBrowserHistory();recordBrowserVisit('https://example.test/a',123);updateBrowserVisitMeta('https://example.test/a',{title:'Old',faviconUrl:'data:image/png,old'});const before=JSON.parse(store)[0];updateBrowserVisitMeta('https://example.test/a',{title,faviconUrl:favicon});cases.push({kind:'history',before,title,favicon,expected:JSON.parse(store)[0]});
}
for(const title of ['', '  ', '\ufeff Title \n', '\u0085Keep', '中文🙂']){
 const handlers:any={};const expected:any[]=[];const view:any={addEventListener:(t:any,fn:any)=>handlers[t]=fn,removeEventListener:()=>{},canGoBack:()=>false,canGoForward:()=>false,getURL:()=>'',getZoomFactor:()=>1,executeJavaScript:async()=>null};bindBrowserWebviewEvents(view,{onPageMeta:m=>expected.push(m),onNavigation:()=>{},onDomReady:()=>{},onMainFrameNavigationStart:()=>{},onLoadStop:()=>{},onCacheFrame:()=>{}});handlers['page-title-updated']({title});cases.push({kind:'title',title,expected:expected[0]?.title??null});
}
writeFileSync(new URL('../crates/backchat-core/tests/fixtures/browser-metadata-oracle.json',import.meta.url),JSON.stringify(cases));console.log(cases.length);
