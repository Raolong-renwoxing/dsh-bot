import AppKit
import Combine
import SwiftUI

@main
@MainActor
struct ChaoBotApp: App {
    @StateObject private var assistant = Assistant()

    var body: some Scene {
        WindowGroup {
            ChatView(assistant: assistant)
                .frame(minWidth: 620, minHeight: 500)
                .task { await assistant.start() }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
                    assistant.stop()
                }
        }
        .defaultSize(width: 820, height: 720)
        .commands {
            CommandGroup(replacing: .newItem) {}
            CommandGroup(replacing: .appSettings) {
                Button("设置…") { Task { await assistant.openSettings() } }
                    .keyboardShortcut(",", modifiers: .command)
                    .disabled(!assistant.online)
            }
        }
    }
}

@MainActor
struct ChatView: View {
    @ObservedObject var assistant: Assistant
    @FocusState private var composing: Bool

    private var writable: Bool {
        assistant.online && !assistant.busy && assistant.snapshot?.writable == true
    }

    private func send() {
        let text = assistant.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard writable, !text.isEmpty else { return }
        Task {
            await assistant.submit("sessions/chaobot/messages", ["content": text])
            composing = true
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            timeline
            Divider()
            if !assistant.error.isEmpty {
                Text(verbatim: assistant.error).foregroundStyle(.orange).padding(.top, 8).textSelection(.enabled)
            }
            HStack(alignment: .bottom, spacing: 12) {
                TextField("给 ChaoBot 发消息", text: $assistant.draft, axis: .vertical)
                    .font(.body).textFieldStyle(.plain).lineLimit(1...8)
                    .focused($composing).onSubmit(send).disabled(assistant.busy)
                    .padding(12)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
                Button(action: send) { Image(systemName: "arrow.up").frame(width: 22, height: 28) }
                    .buttonStyle(.borderedProminent).keyboardShortcut(.return, modifiers: .command)
                    .disabled(!writable || assistant.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .help("发送 ⌘↩")
            }
            .padding(16)
        }
        .navigationTitle("ChaoBot")
        .toolbar {
            ToolbarItemGroup {
                if assistant.online {
                    let linked = assistant.snapshot?.connected == true
                    Label(linked ? "DSH 已连接" : "DSH 未连接", systemImage: linked ? "link" : "link.badge.plus")
                        .labelStyle(.titleAndIcon).foregroundStyle(.secondary)
                } else if assistant.starting {
                    ProgressView().controlSize(.small)
                } else {
                    Button("重试") { Task { await assistant.start() } }
                }
                Button { Task { await assistant.openSettings() } } label: {
                    Label("设置", systemImage: "gearshape")
                }.disabled(!assistant.online || assistant.busy)
            }
        }
        .sheet(isPresented: $assistant.settings) {
            if let config = assistant.config {
                SettingsView(assistant: assistant, form: config)
            }
        }
        .onReceive(Timer.publish(every: 2, on: .main, in: .common).autoconnect()) { _ in
            Task { await assistant.refresh() }
        }
    }

    private var timeline: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 16) {
                    if let snapshot = assistant.snapshot {
                        if snapshot.messages.isEmpty && snapshot.approvals.isEmpty {
                            welcome
                        }
                        ForEach(snapshot.messages) { message in
                            bubble(message)
                            if let id = message.task, message.id.hasPrefix("ack-"),
                               let job = snapshot.tasks.first(where: { $0.id == id }) {
                                jobCard(job)
                            }
                        }
                        ForEach(snapshot.approvals) { approval in approvalCard(approval) }
                    }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .padding(22).frame(maxWidth: 860).frame(maxWidth: .infinity)
            }
            .onChange(of: assistant.snapshot?.messages.last?.id) { _ in
                proxy.scrollTo("bottom", anchor: .bottom)
            }
            .onAppear { proxy.scrollTo("bottom", anchor: .bottom) }
        }
    }

    private var welcome: some View {
        VStack(spacing: 12) {
            Image(systemName: "bubble.left.and.bubble.right.fill").font(.largeTitle).foregroundStyle(Color.accentColor)
            Text("今天想完成什么？").font(.title2.bold())
            Text("首次使用请在设置中连接模型。派单时告诉我工作目录，我会先展示完整方案。")
                .foregroundStyle(.secondary).multilineTextAlignment(.center)
            Button("打开设置") { Task { await assistant.openSettings() } }
        }.frame(maxWidth: .infinity).padding(.vertical, 64)
    }

    private func bubble(_ message: ChatSnapshot.Message) -> some View {
        let mine = message.role == "user"
        return Text(verbatim: message.content)
            .font(.system(size: 15)).lineSpacing(4).textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .padding(13)
            .background(mine ? Color.accentColor.opacity(0.14) : Color(nsColor: .controlBackgroundColor),
                        in: RoundedRectangle(cornerRadius: 15))
            .frame(maxWidth: 660, alignment: mine ? .trailing : .leading)
            .frame(maxWidth: .infinity, alignment: mine ? .trailing : .leading)
    }

    private func jobCard(_ job: ChatSnapshot.Job) -> some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 7) {
                Text(verbatim: "\(job.project) · \(job.id)   \(job.label)").bold()
                if !job.next.isEmpty { Text(verbatim: job.next).foregroundStyle(.secondary) }
                if job.review {
                    Button("已核对") {
                        Task { await assistant.submit("tasks/\(job.id)/control",
                            ["action": "acknowledge", "attemptId": job.attempt]) }
                    }.disabled(!writable)
                }
            }.frame(maxWidth: .infinity, alignment: .leading).padding(5)
        }
    }

    private func approvalCard(_ item: ChatSnapshot.Approval) -> some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                Label("等待审批 · \(item.actionLabel)", systemImage: "exclamationmark.shield").bold()
                Text(verbatim: item.targetPath)
                if let branch = item.branchName { Text(verbatim: branch) }
                Text(verbatim: item.commandPreview).font(.body.monospaced())
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                Text(verbatim: item.impactSummary).foregroundStyle(.secondary)
                HStack {
                    Button("拒绝") { decide(item, "rejected") }
                    Button("同意执行") { decide(item, "approved") }
                }.disabled(!writable)
            }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
        }
    }

    private func decide(_ item: ChatSnapshot.Approval, _ decision: String) {
        Task { await assistant.submit("approvals/\(item.id)/decision", ["decision": decision]) }
    }
}

@MainActor
struct SettingsView: View {
    @ObservedObject var assistant: Assistant
    @State var form: Configuration
    @State private var apiKey = ""
    @State private var secret = ""
    @Environment(\.dismiss) private var dismiss

    init(assistant: Assistant, form: Configuration) {
        self.assistant = assistant
        _form = State(initialValue: form)
    }

    private func save() {
        var value = form
        if !apiKey.isEmpty { value.model.apiKey = apiKey }
        if !secret.isEmpty { value.wecom.secret = secret }
        if value.model.hasApiKey && apiKey.isEmpty && value.model.baseUrl != assistant.config?.model.baseUrl {
            assistant.error = "更换模型地址时请重新填写 API Key。"
            return
        }
        if value.wecom.enabled && (value.wecom.botId.isEmpty || (secret.isEmpty && !value.wecom.hasSecret)) {
            assistant.error = "请补全企业微信机器人 ID 和密钥。"
            return
        }
        guard (1...65535).contains(value.tools.dshBridgePort),
              let data = try? JSONEncoder().encode(value) else {
            assistant.error = "请检查桥接端口。"
            return
        }
        Task { await assistant.write("config", data) }
    }

    var body: some View {
        VStack(alignment: .leading) {
            Text("设置").font(.title2.bold()).padding(.horizontal)
            Form {
                Section("主控模型") {
                    TextField("服务地址", text: $form.model.baseUrl)
                    TextField("模型名称", text: $form.model.modelName)
                    SecureField(form.model.hasApiKey ? "API Key（留空保留）" : "API Key", text: $apiKey)
                }
                Section("DSH Desktop") {
                    TextField("工作目录", text: $form.tools.defaultRepoRoot)
                    TextField("桥接端口", value: $form.tools.dshBridgePort, format: .number.grouping(.never))
                    SecureField("桥接令牌", text: $form.tools.dshBridgeToken)
                }
                Section("企业微信") {
                    Toggle("启用机器人", isOn: $form.wecom.enabled)
                    TextField("机器人 ID", text: $form.wecom.botId)
                    SecureField(form.wecom.hasSecret ? "密钥（留空保留）" : "密钥", text: $secret)
                    TextField("允许的成员 UserID", text: $form.wecom.allowedUserId)
                    Toggle("与指定成员的私聊共享主对话", isOn: $form.wecom.shareDesktop)
                }
            }.formStyle(.grouped)
            if !assistant.error.isEmpty { Text(verbatim: assistant.error).foregroundStyle(.orange).padding(.horizontal) }
            HStack {
                Spacer()
                Button("取消") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("保存") { save() }.keyboardShortcut(.defaultAction)
            }.padding(.horizontal)
        }
        .disabled(assistant.busy).interactiveDismissDisabled(assistant.busy)
        .padding(.vertical).frame(width: 540, height: 650)
    }
}
