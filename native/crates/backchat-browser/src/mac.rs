use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{DefinedClass, define_class, extern_methods, msg_send, rc::Retained, runtime::Bool};
use objc2_app_kit::{NSApplication, NSEvent};
use std::cell::Cell;
#[derive(Default)]
pub struct AppState {
    sending: Cell<Bool>,
}
define_class!(
 #[unsafe(super(NSApplication))]
 #[ivars=AppState]
 pub struct BrowserApplication;
 impl BrowserApplication{
  #[unsafe(method(sendEvent:))]
  unsafe fn send_event(&self,event:&NSEvent){let old=self.ivars().sending.replace(Bool::YES);unsafe{let _:()=msg_send![super(self),sendEvent:event];}self.ivars().sending.set(old);}
 }
 unsafe impl CrAppProtocol for BrowserApplication{
  #[unsafe(method(isHandlingSendEvent))]
  unsafe fn is_handling_send_event(&self)->Bool{self.ivars().sending.get()}
 }
 unsafe impl CrAppControlProtocol for BrowserApplication{
  #[unsafe(method(setHandlingSendEvent:))]
  unsafe fn set_handling_send_event(&self,v:Bool){self.ivars().sending.set(v)}
 }
 unsafe impl CefAppProtocol for BrowserApplication{}
);
impl BrowserApplication {
    extern_methods! {#[unsafe(method(sharedApplication))]fn shared_application()->Retained<Self>;}
}
pub fn setup() {
    let _ = BrowserApplication::shared_application();
}
