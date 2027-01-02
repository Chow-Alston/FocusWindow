import AppKit
import Foundation
import SwiftUI

@MainActor
final class MacUpdateScheduler: ObservableObject {
    static let shared = MacUpdateScheduler()
    @Published private(set) var summary = ""
    @Published private(set) var busy = false
    private var timer: Timer?
    private let defaults = UserDefaults.standard
    private var cache: [String: (String?, String)] = [:]
    private var blockedUntil = Date.distantPast

    private func flag(_ key: String, _ fallback: Bool) -> Bool {
        defaults.object(forKey: key) == nil ? fallback : defaults.bool(forKey: key)
    }
    func start() {
        guard timer == nil else { return }
        if flag("hyea.update.start", true) && permitted() {
            check(all: flag("hyea.update.all", false), manual: false)
        }
        timer = Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { _ in
            Task { @MainActor in MacUpdateScheduler.shared.tick() }
        }
    }
    private func permitted() -> Bool {
        let mode = defaults.string(forKey: "hyea.update.pause") ?? "none"
        if mode == "manual" { return false }
        if mode == "date" {
            guard Date().timeIntervalSince1970 >= defaults.double(forKey: "hyea.update.until") else { return false }
            defaults.set("none", forKey: "hyea.update.pause")
        }
        return true
    }
    private func tick() {
        guard flag("hyea.update.auto", true), permitted() else { return }
        let n = max(1, min(11579, defaults.object(forKey: "hyea.update.minutes") == nil ? 360 : defaults.integer(forKey: "hyea.update.minutes")))
        if Date().timeIntervalSince1970 - defaults.double(forKey: "hyea.update.last") >= Double(n) * 60 {
            check(all: flag("hyea.update.all", false), manual: false)
        }
    }
    func check(all: Bool, manual: Bool) {
        guard !busy else { return }
        guard Date() >= blockedUntil else { summary = "GitHub 限流，稍后重试"; return }
        if manual && defaults.string(forKey: "hyea.update.pause") == "manual" {
            defaults.set("none", forKey: "hyea.update.pause")
        }
        busy = true
        defaults.set(Date().timeIntervalSince1970, forKey: "hyea.update.last")
        Task { @MainActor in
            defer { busy = false }
            var reports: [String] = []
            for repo in (all ? ["FocusWindow", "smooth", "LiveContainer"] : ["FocusWindow"]) {
                guard Date() >= blockedUntil else { reports.append(repo + "：限流"); continue }
                guard let url = URL(string: "https://api.github.com/repos/Chow-Alston/\(repo)/releases/latest") else { continue }
                var request = URLRequest(url: url, timeoutInterval: 15)
                request.setValue("FocusWindow-macOS", forHTTPHeaderField: "User-Agent")
                request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
                if let etag = cache[repo]?.0 { request.setValue(etag, forHTTPHeaderField: "If-None-Match") }
                do {
                    let (data, response) = try await URLSession.shared.data(for: request)
                    guard let http = response as? HTTPURLResponse else { continue }
                    if http.value(forHTTPHeaderField: "X-RateLimit-Remaining") == "0", let raw = http.value(forHTTPHeaderField: "X-RateLimit-Reset"), let reset = Double(raw) {
                        blockedUntil = max(blockedUntil, Date(timeIntervalSince1970: reset))
                    }
                    if http.statusCode == 403 || http.statusCode == 429 {
                        let retry = http.value(forHTTPHeaderField: "Retry-After").flatMap(Double.init) ?? 60
                        blockedUntil = max(blockedUntil, Date().addingTimeInterval(retry))
                    }
                    if http.statusCode == 304, let cached = cache[repo] {
                        reports.append(repo + "：" + cached.1)
                    } else if http.statusCode == 200, let value = try JSONSerialization.jsonObject(with: data) as? [String: Any], let tag = value["tag_name"] as? String {
                        cache[repo] = (http.value(forHTTPHeaderField: "ETag"), tag)
                        reports.append(repo + "：" + tag)
                    } else { reports.append(repo + "：HTTP \(http.statusCode)") }
                } catch { reports.append(repo + "：检查失败") }
            }
            summary = reports.joined(separator: "\n")
            defaults.set(summary, forKey: "hyea.update.summary")
        }
    }
}

@MainActor
struct MacUpdateSettings: View {
    @ObservedObject private var scheduler = MacUpdateScheduler.shared
    @AppStorage("hyea.update.auto") private var automatic = true
    @AppStorage("hyea.update.start") private var startup = true
    @AppStorage("hyea.update.all") private var allApps = false
    @AppStorage("hyea.update.minutes") private var total = 360
    @AppStorage("hyea.update.pause") private var pause = "none"
    @AppStorage("hyea.update.until") private var until: Double = 0
    @AppStorage("hyea.update.summary") private var lastSummary = ""
    @State private var draft = ["0", "6", "0"]
    @State private var date = Date()
    @State private var seconds = 0
    @State private var choosing = false
    @State private var timePhase = false
    @State private var invalid = false
    @FocusState private var focus: Int?
    private let maxima = [7, 24, 59]
    private let units = ["天", "小时", "分钟"]

    private func apply() {
        let v = draft.map { Int($0) ?? 0 }
        let n = v[0] * 1440 + v[1] * 60 + v[2]
        invalid = n == 0
        if !invalid { total = n }
    }
    private func label(_ d: Date) -> String {
        let cal = Calendar.autoupdatingCurrent
        let today = cal.startOfDay(for: Date())
        let offset = cal.dateComponents([.day], from: today, to: cal.startOfDay(for: d)).day ?? 0
        let df = DateFormatter()
        df.locale = .autoupdatingCurrent
        df.dateStyle = .short
        let tf = DateFormatter()
        tf.locale = .autoupdatingCurrent
        tf.timeStyle = .medium
        var prefix = ""
        if (0...3).contains(offset) { prefix = ["今天", "明天", "后天", "大后天"][offset] }
        else if let week = cal.dateInterval(of: .weekOfYear, for: today) {
            let weekday = ["日", "一", "二", "三", "四", "五", "六"][cal.component(.weekday, from: d) - 1]
            if week.contains(d) { prefix = "本周" + weekday }
            else if let end = cal.date(byAdding: .day, value: 7, to: week.end), d >= week.end && d < end { prefix = "下周" + weekday }
        }
        let rendered = df.string(from: d)
        return (prefix.isEmpty ? rendered : "\(prefix)（\(rendered)）") + " " + tf.string(from: d)
    }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Text("软件更新").font(.headline)
                Toggle("自动检查更新", isOn: $automatic)
                HStack(alignment: .bottom, spacing: 12) {
                    ForEach(0..<3, id: \.self) { i in
                        VStack(alignment: .leading, spacing: 4) {
                            if focus == i {
                                Text("0–\(maxima[i])").font(.caption).transition(.scale.combined(with: .opacity))
                            }
                            HStack(spacing: 4) {
                                TextField("0", text: Binding(get: { draft[i] }, set: { raw in
                                    let digits = raw.utf8.filter { (48...57).contains($0) }
                                    let n = digits.reduce(0) { min(maxima[i], $0 * 10 + Int($1 - 48)) }
                                    draft[i] = digits.isEmpty ? "" : String(n)
                                    apply()
                                    if digits.count >= String(maxima[i]).count { focus = i < 2 ? i + 1 : nil }
                                })).focused($focus, equals: i).frame(width: 46)
                                Menu {
                                    ForEach(0...maxima[i], id: \.self) { n in
                                        Button(String(n)) { draft[i] = String(n); apply() }
                                    }
                                } label: { Image(systemName: "chevron.down") }.frame(width: 28)
                                Text(units[i])
                            }
                        }
                    }
                }.animation(.easeInOut(duration: 0.18), value: focus)
                if invalid { Text("至少 1 分钟").foregroundColor(.red) }
                Toggle("启动时检查更新", isOn: $startup)
                Picker("自动检查范围", selection: $allApps) {
                    Text("仅本应用").tag(false)
                    Text("全部应用").tag(true)
                }.pickerStyle(.segmented)
                Text("在以下条件之前不自动检查更新")
                Menu {
                    Button("某日期") {
                        date = max(Date(), Date(timeIntervalSince1970: until))
                        seconds = Calendar.current.component(.second, from: date)
                        withAnimation(.easeInOut(duration: 0.22)) { timePhase = false; choosing = true }
                    }
                    Button("手动检查更新") { pause = "manual"; withAnimation { choosing = false } }
                    Button("取消暂停") { pause = "none"; withAnimation { choosing = false } }
                } label: {
                    Text(pause == "manual" ? "手动检查更新" : pause == "date" ? label(Date(timeIntervalSince1970: until)) : "未暂停")
                }
                if choosing {
                    VStack {
                        if !timePhase {
                            DatePicker("日期", selection: $date, in: Calendar.current.startOfDay(for: Date())..., displayedComponents: .date)
                                .datePickerStyle(.graphical).transition(.opacity.combined(with: .scale(scale: 0.97)))
                            Button("选择时间") { withAnimation(.easeInOut(duration: 0.25)) { timePhase = true } }
                        } else {
                            DatePicker("时间", selection: $date, displayedComponents: .hourAndMinute).datePickerStyle(.stepperField)
                            Stepper("秒：\(String(format: "%02d", seconds))", value: $seconds, in: 0...59)
                            HStack {
                                Button("返回日期") { withAnimation(.easeInOut(duration: 0.25)) { timePhase = false } }
                                Spacer()
                                Button("确定") {
                                    var parts = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: date)
                                    parts.second = seconds
                                    let chosen = Calendar.current.date(from: parts) ?? Date()
                                    until = max(chosen, Date()).timeIntervalSince1970
                                    pause = "date"
                                    withAnimation(.easeInOut(duration: 0.22)) { choosing = false }
                                }
                            }
                        }
                    }
                }
                HStack {
                    Button("手动检查本应用") { scheduler.check(all: false, manual: true) }
                    Button("手动检查全部应用") { scheduler.check(all: true, manual: true) }
                }.disabled(scheduler.busy)
                Text(scheduler.summary.isEmpty ? lastSummary : scheduler.summary).font(.caption)
            }.padding(18)
        }.frame(width: 400, height: choosing ? 550 : 330)
        .onAppear {
            let d = min(7, total / 1440)
            draft = [String(d), String((total - d * 1440) / 60), String(total % 60)]
        }
    }
}
