import {launchApp} from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const app=await launchApp({language:'en'});
try {
 const cdp=await app.page.context().newCDPSession(app.page);
 await cdp.send('Accessibility.enable');
 const capture=async()=>{
  const {nodes}=await cdp.send('Accessibility.getFullAXTree');
  return nodes.filter(n=>!n.ignored && ['button','textbox','combobox','menuitem','option','link','heading'].includes(n.role?.value)).map(n=>({role:n.role?.value,name:n.name?.value,value:n.value?.value,properties:Object.fromEntries((n.properties??[]).map(p=>[p.name,p.value.value]))}));
 };
 const initial=await capture();
 await app.page.locator('textarea').fill('L👩🏽‍💻中文\nB');
 const filled=await capture();
 await app.page.getByRole('button',{name:'Collapse sidebar',exact:true}).click();
 const collapsed=await capture();
 const result={initial,filled,collapsed};
 await writeFile('../migration/original-accessibility.json',JSON.stringify(result,null,2)+'\n');
 console.log(JSON.stringify(result));
} finally {await app.cleanup()}
