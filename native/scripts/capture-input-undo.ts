import{launchApp,injectSession,injectEvent}from'../../e2e/helpers';import{writeFile}from'node:fs/promises';
const a=await launchApp({language:'en'}),cases:any[]=[];
try{
 await a.app.evaluate(({BrowserWindow,ipcMain})=>{BrowserWindow.getAllWindows()[0].setSize(1280,820);ipcMain.removeHandler('session:start');ipcMain.handle('session:start',()=>({}));});await a.page.evaluate(()=>{(globalThis as any).__name=(fn:any)=>fn;});
 const id=await injectSession(a.page,{sessionId:'undo-original'});await injectEvent(a.page,{type:'session.ready',session_id:id,acp_session_id:'undo-acp',agent_id:'claude-acp',config_options:[]});await injectEvent(a.page,{type:'session.event',session_id:id,turn_id:'',event:{sessionUpdate:'session_info_update',title:'Initial 中文🙂'}});
 const definitions:any[]=[
  {name:'typing',steps:[['type','abc'],['key','Meta+z'],['key','Meta+Shift+z']]},
  {name:'typing-pause',steps:[['type','abc'],['wait',2200],['type','def'],['key','Meta+z'],['key','Meta+z']]},
  {name:'typing-spaces',steps:[['type','one two three'],['key','Meta+z'],['key','Meta+z']]},
  {name:'move-break',steps:[['type','abc'],['key','ArrowLeft'],['type','X'],['key','Meta+z'],['key','Meta+z'],['key','Meta+Shift+z'],['key','Meta+Shift+z']]},
  {name:'backspace',steps:[['type','abcdef'],['key','Backspace'],['key','Backspace'],['key','Meta+z'],['key','Meta+z'],['key','Meta+Shift+z'],['key','Meta+Shift+z']]},
  {name:'forward-delete',steps:[['key','Home'],['key','Delete'],['key','Delete'],['key','Meta+z'],['key','Meta+Shift+z']]},
  {name:'selected-replace',steps:[['type','abcdef'],['key','Shift+ArrowLeft'],['key','Shift+ArrowLeft'],['type','XY'],['key','Meta+z'],['key','Meta+z']]},
  {name:'paste',steps:[['type','abc'],['paste','中文🙂'],['type','def'],['key','Meta+z'],['key','Meta+z'],['key','Meta+z']]},
  {name:'cut',steps:[['type','abcdef'],['key','Shift+ArrowLeft'],['key','Shift+ArrowLeft'],['key','Meta+x'],['key','Meta+z'],['key','Meta+Shift+z']]},
  {name:'delete-then-type',steps:[['key','End'],['key','Backspace'],['key','Backspace'],['type','abc'],['key','Meta+z'],['key','Meta+z']]},
  {name:'mixed-delete',steps:[['key','Home'],['key','ArrowRight'],['key','ArrowRight'],['key','Backspace'],['key','Delete'],['type','X'],['key','Meta+z'],['key','Meta+z']]},
  {name:'same-position-nav',steps:[['type','abc'],['key','ArrowRight'],['type','def'],['key','Meta+z'],['key','Meta+z']]},
  {name:'noop-delete',steps:[['type','abc'],['key','Delete'],['type','def'],['key','Meta+z'],['key','Meta+z']]},
  {name:'typed-backspace-all',steps:[['type','ab'],['key','Backspace'],['key','Backspace'],['key','Backspace'],['type','X'],['key','Meta+z'],['key','Meta+z']]},
  {name:'blur-break',steps:[['type','abc'],['key','Tab'],['key','Shift+Tab'],['type','def'],['key','Meta+z'],['key','Meta+z']]},
 ];
 for(const test of definitions){await a.page.getByRole('button',{name:'Task actions',exact:true}).click();await a.page.getByRole('menuitem',{name:'Rename',exact:true}).click();const field=a.page.getByRole('textbox',{name:'Rename',exact:true});await field.waitFor();const rows:any[]=[];const record=async(op:any)=>{await a.page.waitForTimeout(40);rows.push({op,...await field.evaluate((e:HTMLInputElement)=>({text:e.value,selection:[e.selectionStart,e.selectionEnd],direction:e.selectionDirection}))})};await record(['initial']);for(const op of test.steps){if(op[0]==='type')await a.page.keyboard.type(op[1]);else if(op[0]==='key')await a.page.keyboard.press(op[1]);else if(op[0]==='wait')await a.page.waitForTimeout(op[1]);else if(op[0]==='paste'){await a.app.evaluate(({clipboard},text)=>clipboard.writeText(text),op[1]);await a.page.keyboard.press('Meta+v')}await record(op)}cases.push({name:test.name,rows});await a.page.keyboard.press('Escape')}
 await writeFile('../migration/original-input-undo.json',JSON.stringify(cases,null,2));console.log('Captured original controlled input typing/navigation/deletion/clipboard/blur undo groups.');
}finally{await a.cleanup()}
