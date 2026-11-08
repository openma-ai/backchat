import {launchApp} from '../../e2e/helpers';
import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'});
try{
 await a.page.getByRole('link',{name:'Settings',exact:true}).click();
 await a.page.getByPlaceholder('Search settings...').waitFor();
 await a.page.waitForFunction(()=>[...document.querySelectorAll('button')].some(b=>b.textContent?.trim()==='Refresh'&&!b.disabled));
 await a.page.getByRole('button',{name:'Turns',exact:true}).waitFor();
 const focused=()=>a.page.evaluate(()=>{const e=document.activeElement as HTMLElement;return {tag:e.tagName,role:e.getAttribute('role'),label:e.getAttribute('aria-label')||e.getAttribute('placeholder')||e.textContent?.trim(),visible:e.matches(':focus-visible'),rect:e.getBoundingClientRect().toJSON(),outline:getComputedStyle(e).outline,offset:getComputedStyle(e).outlineOffset,font:{family:getComputedStyle(e).fontFamily,size:getComputedStyle(e).fontSize,lineHeight:getComputedStyle(e).lineHeight,weight:getComputedStyle(e).fontWeight,letterSpacing:getComputedStyle(e).letterSpacing}}});
 const panelGeometry=await a.page.locator('header').evaluateAll(es=>es.map(e=>({rect:e.getBoundingClientRect().toJSON(),html:e.outerHTML,children:[...e.querySelectorAll('h1,p,div,button')].map(c=>({text:c.textContent,rect:c.getBoundingClientRect().toJSON(),font:{family:getComputedStyle(c).fontFamily,size:getComputedStyle(c).fontSize,lineHeight:getComputedStyle(c).lineHeight,weight:getComputedStyle(c).fontWeight}}))})));
 const initial=await focused();const search=a.page.getByPlaceholder('Search settings...');await search.focus();
 const forward=[];for(let i=0;i<22;i++){await a.page.keyboard.press('Tab');forward.push(await focused())}
 await search.focus();const backward=[];for(let i=0;i<12;i++){await a.page.keyboard.press('Shift+Tab');backward.push(await focused())}
 await search.fill('ag');const filtered=await a.page.locator('.sidebar-navigation a').evaluateAll(es=>es.map(e=>({text:e.textContent,href:e.getAttribute('href')})));
 await a.page.keyboard.press('Tab');const filteredTab=await focused();await a.page.keyboard.press('Enter');await a.page.waitForTimeout(200);const afterEnter=await focused();
 await search.fill('');await a.page.getByRole('link',{name:'Activity',exact:true}).click();await a.page.getByRole('button',{name:'Turns',exact:true}).waitFor();
 const scroll=a.page.locator('[role=img][aria-label="Activity over the last year"]').locator('../..');
 const scrollState=()=>scroll.evaluate(e=>({width:e.clientWidth,height:e.clientHeight,scrollWidth:e.scrollWidth,scrollHeight:e.scrollHeight,left:e.scrollLeft,top:e.scrollTop,focus:document.activeElement===e,outline:getComputedStyle(e).outline}));
 await scroll.focus();const heatmapScroll={initial:await scrollState(),keys:[] as any[]};
 for(const key of ['ArrowRight','ArrowRight','ArrowLeft','Home','End']){await a.page.keyboard.press(key);await a.page.waitForTimeout(220);heatmapScroll.keys.push({key,...await scrollState()})}
 await a.app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].setSize(960,820));await a.page.waitForTimeout(150);await scroll.focus();
 const narrowHeatmapScroll={initial:await scrollState(),keys:[]as any[]};for(const key of ['ArrowRight','ArrowRight','ArrowLeft']){await a.page.keyboard.press(key);await a.page.waitForTimeout(220);narrowHeatmapScroll.keys.push({key,...await scrollState()})}
 await writeFile('../migration/original-settings-focus.json',JSON.stringify({initial,forward,backward,filtered,filteredTab,afterEnter,heatmapScroll,panelGeometry,narrowHeatmapScroll},null,2));
 console.log('Captured original Settings route focus and full-page keyboard traversal.');
}finally{await a.cleanup()}
