import {launchApp} from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const app=await launchApp();
try {
 await app.app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].setSize(1280,820));
 await app.page.evaluate(async()=>{const c=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...c.appearance,theme:'dark'}})});
 await app.page.evaluate('window.__name = (fn) => fn');
 const cdp=await app.page.context().newCDPSession(app.page);
 await cdp.send('DOM.enable');await cdp.send('CSS.enable');
 const {root}=await cdp.send('DOM.getDocument');
 const selectors=['.home-hero-title','.home-hero-description','.home-suggestion-label','.sidebar-grid-row','textarea'];
 const results=[];
 for(const selector of selectors){const{nodeIds}=await cdp.send('DOM.querySelectorAll',{nodeId:root.nodeId,selector});for(let index=0;index<nodeIds.length;index++){const fonts=await cdp.send('CSS.getPlatformFontsForNode',{nodeId:nodeIds[index]});const metrics=await app.page.locator(selector).nth(index).evaluate((el)=>{const css=getComputedStyle(el);const r=el.getBoundingClientRect();const canvas=document.createElement('canvas');const context=canvas.getContext('2d')!;context.font=`${css.fontWeight} ${css.fontSize} ${css.fontFamily}`;return{text:el.textContent,bounds:{x:r.x,y:r.y,width:r.width,height:r.height},fontFamily:css.fontFamily,fontSize:css.fontSize,fontWeight:css.fontWeight,lineHeight:css.lineHeight,letterSpacing:css.letterSpacing,maxWidth:css.maxWidth,fontFeatureSettings:css.fontFeatureSettings,fontVariationSettings:css.fontVariationSettings,zeroAdvance:context.measureText('0').width,textAdvance:context.measureText(el.textContent??'').width}});results.push({selector,index,...metrics,...fonts});}}
 await writeFile('../migration/font-baseline.json',JSON.stringify(results,null,2)+'\n');
 console.log(JSON.stringify(results.map(r=>({selector:r.selector,index:r.index,text:r.text,bounds:r.bounds,fontWeight:r.fontWeight,zeroAdvance:r.zeroAdvance,fonts:r.fonts})),null,2));
}finally{await app.cleanup()}
