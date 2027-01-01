import Foundation
import CoreGraphics
@main struct PolicyTests {
    static func main() {
        precondition(Platform.qq.defaultArguments == ["--disable-gpu"])
        precondition(Platform.chatgpt.defaultArguments.contains("--use-angle=swiftshader"))
        precondition(!Platform.chatgpt.defaultArguments.contains("--disable-gpu"))
        precondition(Platform.chatgpt.matches("com.openai.codex"))
        precondition(!Platform.chatgpt.matches("example.chatgpt"))
        precondition(LayoutPolicy.pair(.chatgpt,.wechat) == [.wechat,.chatgpt])
        let area=CGRect(x:220,y:20,width:1100,height:700)
        let f=LayoutPolicy.frames(area:area,count:2)
        precondition(f.count==2 && f[0].maxX+8==f[1].minX && f[1].maxX==area.maxX)
        precondition(LayoutPolicy.frames(area:CGRect(x:0,y:0,width:700,height:600),count:2).count==1)
        precondition(LayoutPolicy.railOrder(["chatgpt","wechat","chatgpt"]) == [.chatgpt,.wechat,.qq])
        print("macOS workspace policy tests passed")
    }
}
