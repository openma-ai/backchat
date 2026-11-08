//! CEF 148 / Chromium 148 DevTools embedding adapter.
//! Backchat's original device command opens the real detached DevTools UI and
//! sends Shift+Cmd+M. CEF OSR has no native inspected-view resize, so Chromium's
//! width/height=0 optimization must retain the explicit emulated content size.
//! This changes no device presets or application business rules.
pub const PREPARE: &str = r#"(async () => {
  const deadline = Date.now() + 10000;
  while (!document.querySelector('.root-view') && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  const Host = await import('devtools://devtools/bundled/core/host/host.js');
  const Emulation = await import('devtools://devtools/bundled/models/emulation/emulation.js');
  const host = Host.InspectorFrontendHost.InspectorFrontendHostInstance;
  if (!host.__backchatExplicitViewport) {
    const send = host.sendMessageToBackend.bind(host);
    host.sendMessageToBackend = message => {
      let wire;
      try { wire = JSON.parse(message); } catch { return send(message); }
      if (wire.method === 'Emulation.setDeviceMetricsOverride' && wire.params) {
        const p = wire.params;
        const insets = Emulation.DeviceModeModel.DeviceModeModel.instance().currentInsets();
        if (p.width === 0 && p.screenWidth > 0) p.width = Math.max(1, p.screenWidth - insets.left - insets.right);
        if (p.height === 0 && p.screenHeight > 0) p.height = Math.max(1, p.screenHeight - insets.top - insets.bottom);
        message = JSON.stringify(wire);
      }
      return send(message);
    };
    host.__backchatExplicitViewport = true;
  }
  if (!host.__backchatPageBounds) {
    const setBounds = host.setInspectedPageBounds.bind(host);
    host.setInspectedPageBounds = bounds => {
      setBounds(bounds);
      const model = Emulation.DeviceModeModel.DeviceModeModel.instance();
      console.log('__BACKCHAT_DEVICE_VIEWPORT__' + JSON.stringify({
        enabled: model.enabledSetting().get(), width: bounds.width, height: bounds.height,
        cssWidth: model.appliedDeviceSize().width - model.currentInsets().left - model.currentInsets().right,
        cssHeight: model.appliedDeviceSize().height - model.currentInsets().top - model.currentInsets().bottom
      }));
    };
    host.__backchatPageBounds = true;
  }
  const UI = await import('devtools://devtools/bundled/ui/legacy/legacy.js');
  UI.DockController.DockController.instance().setDockSide('undocked');
  if (!host.__backchatLivePreview) {
    const SDK = await import('devtools://devtools/bundled/core/sdk/sdk.js');
    const Panel = await import('devtools://devtools/bundled/panels/emulation/emulation.js');
    const Screencast = await import('devtools://devtools/bundled/panels/screencast/screencast.js');
    const targetDeadline = Date.now() + 10000;
    let capture, placeholder;
    while (Date.now() < targetDeadline) {
      capture = SDK.TargetManager.TargetManager.instance().primaryPageTarget()?.model(SDK.ScreenCaptureModel.ScreenCaptureModel);
      try { placeholder = Panel.InspectedPagePlaceholder.InspectedPagePlaceholder.instance(); } catch {}
      if (capture && placeholder) break;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    if (capture && placeholder) {
      // Electron supplies a native inspected-page view inside this placeholder.
      // CEF OSR instead uses Chromium's own live screencast and input model.
      const view = new Screencast.ScreencastView.ScreencastView(capture);
      view.initialize();
      // Chromium's standalone view uses fromCharCode(charCode), truncating
      // supplementary Unicode. Forward a complete printable DOM key unchanged.
      const emitKey = view.inputModel.emitKeyEvent.bind(view.inputModel);
      view.inputModel.emitKeyEvent = event => {
        if (event.type === 'keypress' && !event.ctrlKey && !event.metaKey &&
            event.key && [...event.key].length === 1) {
          void view.inputModel.inputAgent.invoke_insertText({text:event.key});
        } else {
          emitKey(event);
        }
      };
      // A canvas cannot host a platform IME composition. A native editable
      // proxy receives ordinary beforeinput/composition events and forwards
      // them through the inspected target's CDP input agent. No page script
      // or fabricated DOM events are used.
      const keyboard = document.createElement('textarea');
      keyboard.setAttribute('aria-label', 'Inspected page keyboard input');
      keyboard.tabIndex = -1;
      keyboard.spellcheck = false;
      Object.assign(keyboard.style, {position:'absolute',width:'1px',height:'1px',opacity:'0',pointerEvents:'none',padding:'0',border:'0'});
      view.element.appendChild(keyboard);
      let composing = false;
      keyboard.addEventListener('keydown', event => {
        event.stopPropagation();
        if (event.isComposing || composing) return;
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'v') return;
        const edit = (event.metaKey || event.ctrlKey) && ({a:'selectAll',c:'copy',x:'cut',z:event.shiftKey?'redo':'undo',y:'redo'})[event.key.toLowerCase()];
        if (edit) {
          void view.inputModel.inputAgent.invoke_dispatchKeyEvent({type:'rawKeyDown',key:event.key,code:event.code,modifiers:view.inputModel.modifiersForEvent(event),windowsVirtualKeyCode:event.keyCode,nativeVirtualKeyCode:event.keyCode,commands:[edit]});
          event.preventDefault();return;
        }
        view.inputModel.emitKeyEvent(event);
        if (event.metaKey || event.ctrlKey || ['Enter','Tab','Backspace','Delete','Escape','ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Home','End','PageUp','PageDown'].includes(event.key)) event.preventDefault();
      });
      keyboard.addEventListener('keyup', event => {
        event.stopPropagation();
        if (!event.isComposing && !composing) view.inputModel.emitKeyEvent(event);
      });
      keyboard.addEventListener('keypress', event => event.stopPropagation());
      keyboard.addEventListener('beforeinput', event => {
        event.stopPropagation();
        if (event.isComposing || composing || event.inputType === 'insertCompositionText') return;
        if (event.data) void view.inputModel.inputAgent.invoke_insertText({text:event.data});
        event.preventDefault();
      });
      keyboard.addEventListener('compositionstart', event => {composing=true;event.stopPropagation();});
      keyboard.addEventListener('compositionupdate', event => {
        event.stopPropagation();
        void view.inputModel.inputAgent.invoke_imeSetComposition({text:event.data,selectionStart:event.data.length,selectionEnd:event.data.length});
      });
      keyboard.addEventListener('compositionend', event => {
        event.stopPropagation();
        composing=false;
        if (event.data) void view.inputModel.inputAgent.invoke_insertText({text:event.data});
        else void view.inputModel.inputAgent.invoke_imeSetComposition({text:'',selectionStart:0,selectionEnd:0});
        keyboard.value='';
      });
      keyboard.addEventListener('paste', event => {
        event.preventDefault();event.stopPropagation();
        const text=event.clipboardData?.getData('text/plain');
        if (text) void view.inputModel.inputAgent.invoke_insertText({text});
      });
      view.canvasElement.focus = () => keyboard.focus({preventScroll:true});
      view.canvasElement.addEventListener('focus', () => keyboard.focus({preventScroll:true}));
      view.canvasElement.addEventListener('mousedown', event => {
        keyboard.style.left=event.offsetX+'px';keyboard.style.top=event.offsetY+'px';
      });
      view.setMinimumSize(0, 0);
      view.navigationBar.style.display = 'none';
      Object.assign(view.element.style, {position:'absolute', inset:'0'});
      Object.assign(view.viewportElement.style, {border:'0', margin:'0', padding:'0', borderRadius:'0'});
      view.canvasContainerElement.style.border = '0';
      view.viewportDimensions = () => ({width:view.element.clientWidth, height:view.element.clientHeight});
      const frame = view.screencastFrame.bind(view);
      view.screencastFrame = (data, metadata) => {
        frame(data, metadata);
        const loaded = view.imageElement.onload;
        view.imageElement.onload = () => {
          loaded();
          // Standalone ScreencastView adds a 44px border; DeviceModeView already
          // owns the device frame and handles, so retain only the page area.
          view.viewportElement.style.width = metadata.deviceWidth * view.screenZoom + 'px';
          view.viewportElement.style.height = metadata.deviceHeight * view.screenZoom + 'px';
          view.repaint();
        };
      };
      const setting = Emulation.DeviceModeModel.DeviceModeModel.instance().enabledSetting();
      const startCasting = view.startCasting.bind(view);
      view.startCasting = async () => {
        if (!setting.get() || !view.isShowing()) return;
        await startCasting();
        if (!setting.get() || !view.isShowing()) view.stopCasting();
      };
      const willHide = view.willHide.bind(view);
      view.willHide = () => {
        clearTimeout(view.deferredCasting);
        delete view.deferredCasting;
        willHide();
      };
      const sync = () => {
        if (setting.get()) {
          view.show(placeholder.contentElement);
          view.startCasting();
        } else {
          view.detach();
        }
      };
      setting.addChangeListener(sync);
      host.__backchatLivePreview = view;
      sync();
    }
  }
  return document.body != null;
})()
"#;
