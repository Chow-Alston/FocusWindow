import AppKit
import ApplicationServices
import Security

// Public AX window operations only. Never enumerate chat controls, read chat text,
// capture a screen, inject code, or reparent another process's NSWindow.
private func attribute(_ element: AXUIElement,_ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    return AXUIElementCopyAttributeValue(element,key as CFString,&value) == .success ? value:nil
}
private func setAttribute(_ element:AXUIElement,_ key:String,_ value:CFTypeRef)->Bool {
    AXUIElementSetAttributeValue(element,key as CFString,value) == .success
}
private func windowFrame(_ window:AXUIElement)->CGRect? {
    guard let pos=attribute(window,kAXPositionAttribute),let size=attribute(window,kAXSizeAttribute),
        CFGetTypeID(pos)==AXValueGetTypeID(),CFGetTypeID(size)==AXValueGetTypeID() else { return nil }
    var point=CGPoint.zero,dimensions=CGSize.zero
    guard AXValueGetValue(pos as! AXValue,.cgPoint,&point),AXValueGetValue(size as! AXValue,.cgSize,&dimensions) else {return nil}
    return CGRect(origin:point,size:dimensions)
}
@discardableResult private func moveWindow(_ window:AXUIElement,_ frame:CGRect)->Bool {
    var p=frame.origin,s=frame.size
    guard let pv=AXValueCreate(.cgPoint,&p),let sv=AXValueCreate(.cgSize,&s) else{return false}
    let resized=setAttribute(window,kAXSizeAttribute,sv)
    let moved=setAttribute(window,kAXPositionAttribute,pv)
    return resized && moved
}
private func minimized(_ window:AXUIElement)->Bool {
    (attribute(window,kAXMinimizedAttribute) as? Bool) ?? false
}
private func minimize(_ window:AXUIElement,_ value:Bool)->Bool {
    setAttribute(window,kAXMinimizedAttribute,value ? kCFBooleanTrue:kCFBooleanFalse)
}
private func trustedBundle(_ url:URL,_ platform:Platform)->Bool {
    guard let bundle=Bundle(url:url),platform.matches(bundle.bundleIdentifier),bundle.executableURL != nil else{return false}
    if platform != .chatgpt {return true}
    // Current unified official app and old bundle ID, with OpenAI Developer ID team.
    var code:SecStaticCode?
    var requirement:SecRequirement?
    guard SecStaticCodeCreateWithPath(url as CFURL,SecCSFlags(),&code)==errSecSuccess,
          let code=code,
          SecRequirementCreateWithString("anchor apple generic and certificate leaf[subject.OU] = \"2DC432GLL2\"" as CFString,SecCSFlags(),&requirement)==errSecSuccess,
          let requirement=requirement else{return false}
    return SecStaticCodeCheckValidity(code,SecCSFlags(),requirement)==errSecSuccess
}
private struct NativeWindow {
    let app: NSRunningApplication
    let element: AXUIElement
    let originalFrame: CGRect
    let originalMinimized: Bool
    let platform: Platform
}
private final class RailOrderButton:NSButton {
    var moved: ((NSPoint)->Void)?
    override func mouseDown(with event:NSEvent) {
        guard isEnabled else{return}
        let origin=event.locationInWindow
        var dragged=false
        highlight(true)
        while let next=NSApp.nextEvent(matching:[.leftMouseDragged,.leftMouseUp],until:.distantFuture,inMode:.eventTracking,dequeue:true) {
            let point=next.locationInWindow
            if abs(point.x-origin.x)>5 || abs(point.y-origin.y)>5 {dragged=true}
            if next.type == .leftMouseUp {
                highlight(false)
                if dragged {moved?(point)}
                else if bounds.contains(convert(point,from:nil)){performClick(nil)}
                return
            }
        }
        highlight(false)
    }
}
private final class WorkspaceController:NSObject,NSApplicationDelegate,NSWindowDelegate {
    private let panel=NSPanel(contentRect:NSRect(x:0,y:0,width:220,height:400),styleMask:[.titled,.closable,.utilityWindow],backing:.buffered,defer:false)
    private let stack=NSStackView()
    private let status=NSTextField(wrappingLabelWithString:"原生窗口编排 · 尚未授权")
    private var buttons:[Platform:NSButton]=[:]
    private var railOrder:[Platform]=Platform.allCases
    private var icons:[Platform:NSImage]=[:]
    private var autoButtons:[Platform:NSButton]=[:]
    private var managed:[Platform:NativeWindow]=[:]
    private var shown:[Platform]=[]
    private var pending:Set<Platform>=[]
    private var launchFlagsApplied:Set<Platform>=[]
    private var split=false
    private var collapsed=false
    private var swapButton:NSButton!
    private var splitButton:NSButton!
    private var poll:Timer?
    private var layoutScreen:NSScreen?
    private var started=false
    private var lastStatus=""
    private let prefs=UserDefaults.standard

    func applicationDidFinishLaunching(_ notification:Notification) {
        layoutScreen=NSScreen.main ?? NSScreen.screens.first
        panel.title="FocusWindow"
        panel.level = .floating
        panel.isFloatingPanel=true
        panel.hidesOnDeactivate=false
        panel.isReleasedWhenClosed=false
        panel.collectionBehavior=[.moveToActiveSpace,.fullScreenAuxiliary]
        panel.delegate=self
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing=9
        stack.translatesAutoresizingMaskIntoConstraints=false
        let content=NSView()
        panel.contentView=content
        content.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo:content.leadingAnchor,constant:12),
            stack.trailingAnchor.constraint(equalTo:content.trailingAnchor,constant:-12),
            stack.topAnchor.constraint(equalTo:content.topAnchor,constant:12)
        ])
        let header=NSButton(title:"工作空间  ▸",target:self,action:#selector(toggleRail))
        stack.addArrangedSubview(header)
        railOrder=LayoutPolicy.railOrder(prefs.stringArray(forKey:"railOrder") ?? [])
        for platform in railOrder {
            let button=RailOrderButton(frame:.zero)
            button.title=platform.label;button.target=self;button.action=#selector(clickPlatform(_:))
            button.tag=Platform.allCases.firstIndex(of:platform)!
            button.bezelStyle = .rounded
            button.moved={[weak self] point in self?.moveRail(platform,to:point)}
            let menu=NSMenu()
            for (title,action) in [("上移",#selector(moveUp(_:))),("下移",#selector(moveDown(_:)))] {
                let item=NSMenuItem(title:title,action:action,keyEquivalent:"")
                item.target=self;item.representedObject=platform.rawValue;menu.addItem(item)
            }
            button.menu=menu
            button.imagePosition = .imageLeading
            button.imageScaling = .scaleProportionallyDown
            button.toolTip=platform.label
            button.setContentHuggingPriority(.defaultLow,for:.horizontal)
            buttons[platform]=button
            stack.addArrangedSubview(button)
            button.widthAnchor.constraint(equalTo:stack.widthAnchor).isActive=true
        }
        swapButton=NSButton(title:"⇄  交换位置",target:self,action:#selector(swapPanes))
        swapButton.isHidden=true
        stack.addArrangedSubview(swapButton)
        splitButton=NSButton(title:"左右分屏",target:self,action:#selector(toggleSplit))
        stack.addArrangedSubview(splitButton)
        stack.addArrangedSubview(NSButton(title:"辅助功能授权",target:self,action:#selector(authorize)))
        stack.addArrangedSubview(NSButton(title:"启动设置",target:self,action:#selector(settings)))
        stack.addArrangedSubview(NSButton(title:"恢复原始窗口",target:self,action:#selector(restoreAll)))
        status.font = .systemFont(ofSize:11)
        status.textColor = .secondaryLabelColor
        stack.addArrangedSubview(status)
        status.widthAnchor.constraint(equalTo:stack.widthAnchor).isActive=true
        placeRail()
        panel.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps:true)
        updateUI()
        // Explicit opt-in; no first-launch client auto-start.
        poll=Timer.scheduledTimer(withTimeInterval:0.6,repeats:true){[weak self] _ in self?.tick()}
        NotificationCenter.default.addObserver(self,selector:#selector(screenChanged),name:NSApplication.didChangeScreenParametersNotification,object:nil)
        if AXIsProcessTrusted() { startAuto() }
    }

    private func reorderRail(_ platform:Platform,index:Int) {
        guard let from=railOrder.firstIndex(of:platform),index>=0,index<railOrder.count,from != index else{return}
        railOrder.remove(at:from);railOrder.insert(platform,at:index)
        prefs.set(railOrder.map{$0.rawValue},forKey:"railOrder")
        for p in railOrder {
            if let b=buttons[p]{stack.removeArrangedSubview(b);b.removeFromSuperview()}
        }
        for (i,p) in railOrder.enumerated() {
            if let b=buttons[p]{stack.insertArrangedSubview(b,at:i+1);b.widthAnchor.constraint(equalTo:stack.widthAnchor).isActive=true}
        }
        updateUI()
    }
    private func moveRail(_ platform:Platform,to point:NSPoint) {
        let local=stack.convert(point,from:nil)
        guard let target=railOrder.indices.min(by:{a,b in
            abs((buttons[railOrder[a]]?.frame.midY ?? 0)-local.y)<abs((buttons[railOrder[b]]?.frame.midY ?? 0)-local.y)
        }) else{return}
        reorderRail(platform,index:target)
    }
    @objc private func moveUp(_ sender:NSMenuItem) {
        if let raw=sender.representedObject as? String,let p=Platform(rawValue:raw),let i=railOrder.firstIndex(of:p){reorderRail(p,index:i-1)}
    }
    @objc private func moveDown(_ sender:NSMenuItem) {
        if let raw=sender.representedObject as? String,let p=Platform(rawValue:raw),let i=railOrder.firstIndex(of:p){reorderRail(p,index:i+1)}
    }

    private func tell(_ text:String) {
        lastStatus=text
        status.stringValue=text
        status.toolTip=text
    }
    private func bundleURL(_ platform:Platform)->URL? {
        let roots=[URL(fileURLWithPath:"/Applications",isDirectory:true),
                   FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications",isDirectory:true)]
        for filename in platform.filenames {
            for root in roots {
                let url=root.appendingPathComponent(filename)
                if trustedBundle(url,platform){return url}
            }
        }
        for id in platform.identifiers {
            if let url=NSWorkspace.shared.urlForApplication(withBundleIdentifier:id),trustedBundle(url,platform){return url}
        }
        return nil
    }
    private func running(_ platform:Platform)->[NSRunningApplication] {
        NSWorkspace.shared.runningApplications.filter{!$0.isTerminated && platform.matches($0.bundleIdentifier)}
    }
    private func locate(_ platform:Platform)->NativeWindow? {
        guard AXIsProcessTrusted() else{return nil}
        if let old=managed[platform], !old.app.isTerminated,windowFrame(old.element) != nil{return old}
        for app in running(platform) {
            guard let url=app.bundleURL, trustedBundle(url,platform) else{continue}
            let root=AXUIElementCreateApplication(app.processIdentifier)
            AXUIElementSetMessagingTimeout(root,0.25)
            let windows=(attribute(root,kAXWindowsAttribute) as? [AXUIElement]) ?? []
            for window in windows {
                AXUIElementSetMessagingTimeout(window,0.25)
                guard let frame=windowFrame(window),frame.width>=180,frame.height>=150 else{continue}
                let subrole=attribute(window,kAXSubroleAttribute) as? String
                guard subrole==nil || subrole==kAXStandardWindowSubrole || subrole==kAXDialogSubrole else{continue}
                let native=NativeWindow(app:app,element:window,originalFrame:frame,originalMinimized:minimized(window),platform:platform)
                managed[platform]=native
                return native
            }
        }
        return nil
    }
    @objc private func authorize(){
        let options=[kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String:true] as CFDictionary
        if AXIsProcessTrustedWithOptions(options){tell("已授权");startAuto()}
        else{tell("请在系统设置 → 隐私与安全性 → 辅助功能，允许 FocusWindow。")}
    }
    private func startAuto() {
        guard !started else{return}
        started=true
        for p in Platform.allCases where prefs.bool(forKey:"auto."+p.rawValue) {launch(p,selectWhenReady:false)}
    }
    @objc private func clickPlatform(_ sender:NSButton){
        let p=Platform.allCases[sender.tag]
        guard AXIsProcessTrusted() else{authorize();return}
        if shown.contains(p) {
            guard let w=managed[p],minimize(w.element,true) else{tell("客户端拒绝最小化，保持原状");return}
            shown.removeAll{$0==p}
            applyLayout()
            return
        }
        if let native=locate(p) {
            if p != .wechat && !launchFlagsApplied.contains(p) {
                tell("已运行的 "+p.label+" 无法补加兼容参数；若需兼容启动，请正常退出后再点。")
            }
            choose(native.platform)
        } else if !running(p).isEmpty {
            tell(p.label+" 已运行，等待可管理的登录/主窗口。")
            pending.insert(p);selectPending.insert(p);deadlines[p]=Date().addingTimeInterval(45)
        } else {launch(p,selectWhenReady:true)}
    }
    private var selectPending:Set<Platform>=[]
    private var deadlines:[Platform:Date]=[:]
    private func launch(_ platform:Platform,selectWhenReady:Bool) {
        guard AXIsProcessTrusted(),!pending.contains(platform) else{return}
        if !running(platform).isEmpty {
            if selectWhenReady,locate(platform) != nil{choose(platform)}
            else{tell(platform.label+" 已运行；不会强制退出或重复启动。")}
            return
        }
        guard let url=bundleURL(platform) else{tell("未找到受支持的 "+platform.label+" 原生应用。");return}
        if selectWhenReady {selectPending.insert(platform)}
        pending.insert(platform);deadlines[platform]=Date().addingTimeInterval(55)
        tell("正在启动 "+platform.label+"…");updateUI()
        let start = {[weak self] in
            guard let self=self else{return}
            // Do not use a browser/PWA or an unflagged launch fallback.
            let config=NSWorkspace.OpenConfiguration()
            config.arguments=platform.defaultArguments
            config.activates=selectWhenReady
            config.createsNewApplicationInstance=false
            config.allowsRunningApplicationSubstitution=false
            NSWorkspace.shared.openApplication(at:url,configuration:config){app,error in
                DispatchQueue.main.async {
                    if let error=error {
                        self.pending.remove(platform);self.selectPending.remove(platform)
                        self.deadlines.removeValue(forKey:platform)
                        self.tell(platform.label+" 启动失败："+error.localizedDescription)
                    } else if app != nil {
                        self.launchFlagsApplied.insert(platform)
                        self.tell(platform.label+" 已提交兼容启动参数，等待原生窗口。")
                    }
                    self.updateUI()
                }
            }
        }
        if platform == .chatgpt {
            // Probe real HTTPS via system networking. Never write proxy settings.
            // Launch installed Clash Verge only if absent from running apps.
            let clash=URL(fileURLWithPath:"/Applications/Clash Verge.app")
            if let id=Bundle(url:clash)?.bundleIdentifier,
                NSRunningApplication.runningApplications(withBundleIdentifier:id).isEmpty {
                let config=NSWorkspace.OpenConfiguration();config.activates=false
                NSWorkspace.shared.openApplication(at:clash,configuration:config){_,_ in}
            }
            checkChatGPTNetwork(attempt:0){[weak self] ok in
                guard let self=self else{return}
                if ok {start()}
                else {
                    self.pending.remove(platform);self.selectPending.remove(platform)
                    self.deadlines.removeValue(forKey:platform)
                    self.tell("ChatGPT HTTPS 检查失败。检查网络/代理后重试。");self.updateUI()
                }
            }
        } else {start()}
    }
    private func checkChatGPTNetwork(attempt:Int,completion:@escaping (Bool)->Void){
        var request=URLRequest(url:URL(string:"https://chatgpt.com/")!,timeoutInterval:5)
        request.httpMethod="HEAD"
        URLSession.shared.dataTask(with:request){_,response,error in
            let code=(response as? HTTPURLResponse)?.statusCode ?? 0
            let ok=error==nil && ((200..<400).contains(code)||code==401)
            DispatchQueue.main.async {
                if !ok && attempt<3 {
                    DispatchQueue.main.asyncAfter(deadline:.now()+1.5){[weak self] in
                        self?.checkChatGPTNetwork(attempt:attempt+1,completion:completion)
                    }
                } else {completion(ok)}
            }
        }.resume()
    }
    private func tick(){
        guard AXIsProcessTrusted() else{updateUI();return}
        startAuto()
        for platform in Array(pending) {
            if locate(platform) != nil {
                pending.remove(platform);deadlines.removeValue(forKey:platform)
                if selectPending.remove(platform) != nil {choose(platform)}
            } else if let deadline=deadlines[platform],deadline<Date() {
                pending.remove(platform);selectPending.remove(platform);deadlines.removeValue(forKey:platform)
                tell(platform.label+" 未出现可管理窗口，未强制启动其他程序。")
            }
        }
        var changed=false
        for p in Array(managed.keys) {
            guard let w=managed[p] else{continue}
            if w.app.isTerminated || windowFrame(w.element)==nil {
                managed.removeValue(forKey:p)
                if w.app.isTerminated {launchFlagsApplied.remove(p)}
                if shown.contains(p) {
                    if locate(p)==nil{shown.removeAll{$0==p}}
                    changed=true
                }
            }
        }
        if changed{applyLayout()}
        updateUI()
    }
    private func choose(_ platform:Platform) {
        guard let w=locate(platform) else{return}
        if !split {
            for p in shown where p != platform {
                if let old=managed[p], !minimize(old.element,true){tell("原窗口无法收起");return}
            }
            shown=[platform]
        } else if !shown.contains(platform) {
            if shown.count>=2 {
                let removed=shown.removeLast()
                if let old=managed[removed],!minimize(old.element,true){shown.append(removed);tell("原窗口无法收起");return}
            }
            shown.append(platform)
            if shown.count==2 {
                shown=LayoutPolicy.pair(shown[0],shown[1])
                if !collapsed{collapsed=true;placeRail()}
            }
        }
        _=minimize(w.element,false)
        applyLayout()
        w.app.activate(options:[.activateIgnoringOtherApps])
        AXUIElementPerformAction(w.element,kAXRaiseAction as CFString)
    }
    @objc private func toggleSplit(){
        split.toggle()
        if !split && shown.count==2 {
            let removed=shown.removeLast()
            if let w=managed[removed],!minimize(w.element,true){shown.append(removed);split=true;tell("窗口无法收起");return}
        }
        applyLayout()
    }
    @objc private func swapPanes(){
        guard shown.count==2 else{return}
        shown.swapAt(0,1);applyLayout()
    }
    @objc private func toggleRail(){collapsed.toggle();placeRail();applyLayout()}
    @objc private func screenChanged(){layoutScreen=panel.screen ?? NSScreen.main;placeRail();applyLayout()}
    private func placeRail(){
        guard let screen=layoutScreen else{return}
        let r=screen.visibleFrame
        let width:CGFloat=collapsed ? 86:220
        panel.setFrame(CGRect(x:r.minX+8,y:r.minY+8,width:width,height:r.height-16),display:true,animate:!NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
        updateUI()
    }
    private func workArea()->CGRect? {
        guard let screen=layoutScreen,let primary=NSScreen.screens.first else{return nil}
        let r=screen.visibleFrame
        let x=panel.frame.maxX+8
        // AX is top-left global coordinates, AppKit is bottom-left.
        return CGRect(x:x,y:primary.frame.maxY-r.maxY,width:max(0,r.maxX-x-8),height:r.height)
    }
    private func applyLayout(){
        guard let area=workArea() else{return}
        let frames=LayoutPolicy.frames(area:area,count:shown.count)
        if frames.count<shown.count {
            let removed=shown.removeLast()
            if let w=managed[removed]{_ = minimize(w.element,true)}
            tell("当前屏幕宽度不足，恢复单窗口。")
        }
        var success=true
        for (p,frame) in zip(shown,frames) {
            guard let w=managed[p] else{continue}
            _=minimize(w.element,false)
            if !moveWindow(w.element,frame){success=false}
            AXUIElementPerformAction(w.element,kAXRaiseAction as CFString)
        }
        if !success{tell("原生窗口拒绝尺寸或位置调整；未裁切，也未强制接管。")}
        updateUI()
    }
    private func updateUI(){
        for p in Platform.allCases {
            guard let b=buttons[p] else{continue}
            if icons[p]==nil {
                let image: NSImage?
                if let url=running(p).first?.bundleURL ?? bundleURL(p){
                    image=NSWorkspace.shared.icon(forFile:url.path)
                }else{image=NSImage(systemSymbolName:p == .chatgpt ? "sparkle" : "message",accessibilityDescription:p.label)}
                image?.size=NSSize(width:28,height:28)
                icons[p]=image
            }
            b.image=icons[p]
            b.title=collapsed ? "" : p.label+(pending.contains(p) ? " · 启动中":"")
            b.contentTintColor=shown.contains(p) ? .systemBlue:nil
            b.state=shown.contains(p) ? .on:.off
            b.toolTip=p.label+(shown.contains(p) ? " · 展示中":"")
        }
        swapButton?.isHidden=shown.count != 2
        splitButton?.title=collapsed ? (split ? "▥":"▯"):(split ? "关闭分屏":"左右分屏")
        status.isHidden=collapsed
        if !AXIsProcessTrusted(){status.stringValue="需要辅助功能授权。"}
        else if !lastStatus.isEmpty{status.stringValue=lastStatus}
    }
    @objc private func settings(){
        let alert=NSAlert()
        alert.messageText="兼容启动与独立自动启动"
        alert.informativeText="QQ: --disable-gpu\nChatGPT: --use-gl=angle --use-angle=swiftshader --disable-gpu-compositing\n仅对新启动进程有效；不会自动退出已运行应用。"
        let checks=NSStackView()
        checks.orientation = .vertical
        checks.frame=NSRect(x:0,y:0,width:270,height:100)
        autoButtons.removeAll()
        for p in Platform.allCases{
            let b=NSButton(checkboxWithTitle:"自动启动 "+p.label,target:nil,action:nil)
            b.state=prefs.bool(forKey:"auto."+p.rawValue) ? .on:.off
            autoButtons[p]=b;checks.addArrangedSubview(b)
        }
        alert.accessoryView=checks
        alert.addButton(withTitle:"保存");alert.addButton(withTitle:"取消")
        if alert.runModal() == .alertFirstButtonReturn {
            for (p,b) in autoButtons{prefs.set(b.state == .on,forKey:"auto."+p.rawValue)}
        }
    }
    @objc private func restoreAll(){
        for w in managed.values where !w.app.isTerminated {
            _=minimize(w.element,false)
            _=moveWindow(w.element,w.originalFrame)
            _=minimize(w.element,w.originalMinimized)
        }
        managed.removeAll();shown.removeAll();updateUI()
    }
    func windowWillClose(_ notification:Notification){NSApp.terminate(nil)}
    func applicationWillTerminate(_ notification:Notification){
        poll?.invalidate();restoreAll()
    }
}
let app=NSApplication.shared
private let controller=WorkspaceController()
app.setActivationPolicy(.regular)
app.delegate=controller
app.run()
