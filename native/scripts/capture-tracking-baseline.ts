import {launchApp} from '../../e2e/helpers';
import {writeFile} from 'node:fs/promises';
const a=await launchApp();
try {
 const values=await a.page.evaluate(()=>{
  const result=[];
  for(const text of ['Hello world','你好，验证原生输入','office affine','👩‍💻 café'])for(const tracking of [0,-0.28,1]){
   const el=document.createElement('span');el.textContent=text;Object.assign(el.style,{fontFamily:'-apple-system,BlinkMacSystemFont,sans-serif',fontWeight:'430',fontSize:'14px',letterSpacing:`${tracking}px`,whiteSpace:'pre',position:'absolute'});document.body.append(el);const range=document.createRange();range.selectNodeContents(el);result.push({text,tracking,width:range.getBoundingClientRect().width});el.remove();
  }return result;
 });await writeFile('../migration/original-tracking-metrics.json',JSON.stringify(values,null,2));
}finally{await a.cleanup()}
