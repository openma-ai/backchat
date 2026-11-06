import { launchApp } from '../../e2e/helpers';
const a=await launchApp();
try{
 await a.app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].setSize(1280,820));
 await a.page.evaluate(async()=>{const c=await window.backchat.settingsGet();await window.backchat.settingsPatch({appearance:{...c.appearance,theme:'dark'}})});
 await a.page.screenshot({path:'../validation/original-home-dark.png'});
 await a.page.getByText('Settings',{exact:true}).click();
 await a.page.screenshot({path:'../validation/original-settings.png'});
}catch(e){console.error(e);process.exitCode=1}finally{await a.cleanup()}
