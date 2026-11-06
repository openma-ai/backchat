import { launchApp } from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const a=await launchApp();
try{
 await a.page.evaluate("window.__name = (fn) => fn");
 const results=[];
 for(const theme of ['light','dark'])for(const [width,height] of [[1280,820],[1024,768],[720,480]]){
  await a.app.evaluate(({BrowserWindow},s)=>BrowserWindow.getAllWindows()[0].setSize(s[0],s[1]),[width,height]);
  await a.page.evaluate(async(theme)=>{const c=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...c.appearance,theme}})},theme);
  await a.page.waitForTimeout(100);
  const data=await a.page.evaluate(()=>{
   const selectors=['aside','.sidebar-host-chrome','.sidebar-grid-row','.home-hero-title','.home-hero-subtitle','.home-suggestion-card','.composer-card','.composer-body','.composer-footer','.composer-toolbar','.composer-stack-card','[contenteditable="true"]','textarea'];
   const css=(el:Element)=>{const s=getComputedStyle(el),r=el.getBoundingClientRect();return {tag:el.tagName,class:el.className,text:(el.textContent??'').slice(0,160),bounds:{x:r.x,y:r.y,width:r.width,height:r.height},style:Object.fromEntries(['display','position','flexDirection','alignItems','justifyContent','gap','paddingTop','paddingBottom','paddingLeft','paddingRight','marginTop','marginBottom','fontFamily','fontSize','fontWeight','lineHeight','letterSpacing','borderRadius','borderWidth','backgroundColor','color','boxShadow','minHeight','maxHeight','minWidth','maxWidth'].map(k=>[k,(s as any)[k]]))}};
   const root=getComputedStyle(document.documentElement);
   return {tokens:Object.fromEntries(Array.from(root).filter(k=>k.startsWith('--')).map(k=>[k,root.getPropertyValue(k).trim()])),elements:Object.fromEntries(selectors.map(s=>[s,Array.from(document.querySelectorAll(s)).map(css)]))};
  });results.push({theme,width,height,...data});
 }
 await writeFile('../migration/layout-token-baseline.json',JSON.stringify(results,null,2)+'\n');
}finally{await a.cleanup()}
