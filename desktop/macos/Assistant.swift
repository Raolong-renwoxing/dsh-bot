import AppKit
import Combine
import SwiftUI
import UserNotifications

struct ChatSnapshot: Decodable {
    struct Message: Decodable, Identifiable {
        let id, role, content: String
        let task: String?
    }
    struct Job: Decodable, Identifiable {
        let id, project, label, next, attempt, status: String
        let review: Bool
    }
    struct Approval: Decodable, Identifiable {
        let id, actionLabel, commandPreview, targetPath, impactSummary: String
        let branchName: String?
    }
    let messages: [Message]
    let tasks: [Job]
    let approvals: [Approval]
    let connected, writable: Bool
}

// Keep the server's safety policy unchanged. Secret fields are absent in
// masked GET responses, and only new values are sent back on save.
struct Configuration: Codable {
    struct Model: Codable {
        var provider, baseUrl, modelName: String
        var apiKey: String?
        var hasApiKey: Bool
    }
    struct WeCom: Codable {
        var enabled, shareDesktop, hasSecret: Bool
        var botId, allowedUserId: String
        var secret: String?
    }
    struct Tools: Codable {
        var defaultWorker, defaultRepoRoot, dshBridgeToken: String
        var dshBridgePort: Int
    }
    struct Safety: Codable {
        let requireHighRiskApproval, isolateWorktreesByDefault: Bool
        let stallTimeoutSecs, turnTimeoutSecs, maxConcurrentTasks: Int
        let highRiskActions: [String]
    }
    var model: Model
    var wecom: WeCom
    var tools: Tools
    let safety: Safety
}

private struct Reply: Decodable {
    let ok: Bool
    let message: String?
}

private struct Failure: LocalizedError {
    let reason: String
    var errorDescription: String? { reason }
}

private final class LocalSession: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

@MainActor
final class Assistant: ObservableObject {
    @Published var snapshot: ChatSnapshot?
    @Published var config: Configuration?
    @Published var draft = ""
    @Published var error = ""
    @Published var busy = false
    @Published var online = false
    @Published var starting = false
    @Published var settings = false
    private var child: Process?
    private var lifetime: Pipe?
    private var output: Pipe?
    private var changes: [String: String]?
    private var refreshing = false
    private let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]
        config.httpShouldSetCookies = false
        return URLSession(configuration: config, delegate: LocalSession(), delegateQueue: nil)
    }()

    func start() async {
        guard child == nil else { return }
        starting = true
        defer { starting = false }
        error = ""
        let process = Process()
        let input = Pipe(), ready = Pipe()
        process.executableURL = Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/chaobot-core")
        process.currentDirectoryURL = FileManager.default.homeDirectoryForCurrentUser
        var env = ProcessInfo.processInfo.environment
        env["CHAOBOT_APP_PIPE"] = "1"
        env["RUST_MIN_STACK"] = "16777216"
        process.environment = env
        process.standardInput = input
        process.standardOutput = ready
        do {
            try process.run()
            child = process
            lifetime = input
            output = ready
            for try await line in ready.fileHandleForReading.bytes.lines {
                guard line == "CHAOBOT_READY" else { continue }
                online = true
                await refresh()
                return
            }
            throw Failure(reason: "后台未启动，请检查本机 8787 端口是否被占用。")
        } catch {
            stop()
            self.error = error.localizedDescription
        }
    }

    func stop() {
        online = false
        try? lifetime?.fileHandleForWriting.close()
        lifetime = nil
        output = nil
        child = nil
    }

    private func request(_ path: String, method: String = "GET", body: Data? = nil) async throws -> Data {
        guard child?.isRunning == true else { throw Failure(reason: "本机后台已退出。") }
        var request = URLRequest(url: URL(string: "http://127.0.0.1:8787/api/" + path)!)
        request.httpMethod = method
        request.httpBody = body
        request.timeoutInterval = method == "GET" ? 5 : 40
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("chaobot-macos", forHTTPHeaderField: "X-ChaoBot-Client")
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            let reply = try? JSONDecoder().decode(Reply.self, from: data)
            throw Failure(reason: reply?.message ?? "本机请求失败，请先核对最新状态。")
        }
        return data
    }

    func refresh() async {
        guard child?.isRunning == true else {
            if online {
                stop()
                error = "本机后台已退出，请重新连接。"
            }
            return
        }
        guard online, !refreshing else { return }
        refreshing = true
        defer { refreshing = false }
        do {
            let data = try await request("chat")
            let current = try JSONDecoder().decode(ChatSnapshot.self, from: data)
            notifyChanges(current)
            snapshot = current
            if !current.writable { error = "数据目录当前只读，请检查权限或其他实例。" }
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func notifyChanges(_ current: ChatSnapshot) {
        var updated: [String: String] = [:]
        for job in current.tasks { updated[job.id] = job.status }
        for item in current.approvals { updated[item.id] = "pending" }
        defer { changes = updated }
        guard let previous = changes, !NSApp.isActive else { return }
        let alerts = ["completed", "failed", "needs_review", "waiting_input", "waiting_dsh_approval", "waiting_dsh_input"]
        let changed = current.tasks.first { previous[$0.id] != $0.status && alerts.contains($0.status) }
        let pending = current.approvals.contains { previous[$0.id] == nil }
        guard pending || changed != nil else { return }
        let content = UNMutableNotificationContent()
        content.title = "ChaoBot"
        content.body = pending ? "有新的操作需要你确认" : (changed?.label ?? "任务有更新")
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert]) { allowed, _ in
            if allowed {
                center.add(UNNotificationRequest(identifier: "chat-update", content: content, trigger: nil),
                           withCompletionHandler: nil)
            }
        }
    }

    func openSettings() async {
        do {
            let data = try await request("config")
            config = try JSONDecoder().decode(Configuration.self, from: data)
            error = ""
            settings = true
        } catch { self.error = error.localizedDescription }
    }

    func submit(_ path: String, _ body: [String: String]) async {
        guard let data = try? JSONSerialization.data(withJSONObject: body) else { return }
        await write(path, data)
    }

    func write(_ path: String, _ body: Data) async {
        guard online, !busy, snapshot?.writable == true else { return }
        busy = true
        defer { busy = false }
        error = ""
        do {
            let data = try await request(path, method: path == "config" ? "PUT" : "POST", body: body)
            let reply = try JSONDecoder().decode(Reply.self, from: data)
            guard reply.ok else { throw Failure(reason: reply.message ?? "请求未被受理。") }
            if path == "config" {
                settings = false
                config = nil
                changes = nil
                snapshot = nil
            } else if path == "sessions/chaobot/messages" {
                draft = ""
            }
        } catch {
            self.error = error is Failure ? error.localizedDescription : "送达状态未知，请核对记录后再操作。"
        }
        await refresh()
    }
}
