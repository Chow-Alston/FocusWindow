import Foundation
import CoreGraphics

enum Platform: String, CaseIterable, Codable {
    case wechat, qq, chatgpt
    var label: String {
        switch self { case .wechat: return "微信"; case .qq: return "QQ"; case .chatgpt: return "ChatGPT" }
    }
    var identifiers: [String] {
        switch self {
        case .wechat: return ["com.tencent.xinwechat"]
        case .qq: return ["com.tencent.qq"]
        case .chatgpt: return ["com.openai.codex","com.openai.chat"]
        }
    }
    var filenames: [String] {
        switch self {
        case .wechat: return ["WeChat.app"]
        case .qq: return ["QQ.app"]
        case .chatgpt: return ["ChatGPT.app","Codex.app"]
        }
    }
    var weight: Int { switch self {case .wechat:return 0;case .qq:return 1;case .chatgpt:return 4} }
    func matches(_ id: String?) -> Bool { id.map { identifiers.contains($0.lowercased()) } ?? false }
    var defaultArguments: [String] {
        switch self {
        case .wechat: return []
        case .qq: return ["--disable-gpu"]
        case .chatgpt: return ["--use-gl=angle","--use-angle=swiftshader","--disable-gpu-compositing"]
        }
    }
}
struct LayoutPolicy {
    static let gap: CGFloat = 8
    static let minimumPane: CGFloat = 420
    static func frames(area: CGRect, count:Int, fraction:CGFloat = 0.5) -> [CGRect] {
        guard count > 0, area.width > 0, area.height > 0 else { return [] }
        guard count > 1, area.width >= minimumPane*2+gap else { return [area] }
        let available=area.width-gap
        let w=min(max(available*fraction,minimumPane),available-minimumPane).rounded()
        return [CGRect(x:area.minX,y:area.minY,width:w,height:area.height),
                CGRect(x:area.minX+w+gap,y:area.minY,width:available-w,height:area.height)]
    }
    static func pair(_ a: Platform,_ b:Platform)->[Platform] {
        a.weight <= b.weight ? [a,b]:[b,a]
    }
}

extension LayoutPolicy {
    static func railOrder(_ saved:[String])->[Platform] {
        var result:[Platform]=[]
        for raw in saved {
            if let p=Platform(rawValue:raw),!result.contains(p){result.append(p)}
        }
        for p in Platform.allCases where !result.contains(p){result.append(p)}
        return result
    }
}
