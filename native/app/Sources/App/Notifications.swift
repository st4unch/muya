// Permission-prompt notifications from the running app (PRD AC12, native path). Posted through
// UNUserNotificationCenter, so they carry Muya's bundle identity and icon, and a click selects the session that asked.
// While the app is attached muyad stays silent (prompt_watch.rs), so this is the only notice for a prompt.
//
// Permission to post is asked at the first prompt that needs a notice, never at launch. "Do Not Disturb" / Focus is the
// system's: banners use the default interruption level, so a Focus mode holds them back like any other app's.
// Test hooks: under a debug socket the app never opens the system's permission dialog (MUYA_NOTIFY_PROMPT=1 allows it).

import AppKit
import UserNotifications

final class PromptNotifier: NSObject, UNUserNotificationCenterDelegate {
    private weak var store: Store?
    private var tracker = PromptNoticeTracker()
    private let env = ProcessInfo.processInfo.environment

    /// What was handed to the notification center, oldest first (diagnostics and the debug socket).
    private(set) var posted: [(session: UInt64, title: String, body: String, outcome: String)] = []
    private(set) var authorization = "unknown"

    init(store: Store) {
        self.store = store
        super.init()
    }

    private var center: UNUserNotificationCenter? {
        // A bare executable (swift tests, scripts) has no bundle: UNUserNotificationCenter would trap.
        guard Bundle.main.bundleIdentifier != nil, Bundle.main.bundlePath.hasSuffix(".app") else { return nil }
        let c = UNUserNotificationCenter.current()
        if c.delegate == nil { c.delegate = self }
        return c
    }

    private var mayAskForPermission: Bool { env["MUYA_DEBUG_SOCKET"] == nil || env["MUYA_NOTIFY_PROMPT"] == "1" }
    private var disabled: Bool { env["MUYA_MOCK"] == "1" }

    /// Called whenever a session's screen state changed (Store.evaluateAutoAllow): a prompt nobody has been told about yet
    /// gets one notification, unless the operator is looking at that session right now.
    func check() {
        guard !disabled, let store else { return }
        var prompting: [UInt64: String] = [:]
        for s in store.sessions where s.exited == nil {
            if let sc = s.screen, sc.permission { prompting[s.id] = sc.promptKey }
        }
        for id in tracker.fresh(prompting: prompting) {
            guard let s = store.sessions.first(where: { $0.id == id }), let key = prompting[id] else { continue }
            let windowVisible = NSApp.windows.contains { $0.isVisible && !$0.isMiniaturized }
            guard PromptNotice.shouldPost(appActive: NSApp.isActive, windowVisible: windowVisible, isSelected: store.selected === s) else { continue }
            let p = InspectorApproval.parse(promptKey: key)
            post(session: id, title: PromptNotice.title, body: PromptNotice.body(tool: p.tool, target: p.target))
        }
    }

    private func post(session: UInt64, title: String, body: String) {
        let index = posted.count
        posted.append((session, title, body, "pending"))
        guard let center else { posted[index].outcome = "no-bundle"; return }
        center.getNotificationSettings { [weak self] settings in
            DispatchQueue.main.async {
                guard let self else { return }
                self.authorization = Self.name(settings.authorizationStatus)
                switch settings.authorizationStatus {
                case .authorized, .provisional, .ephemeral: self.add(index, session, title, body, center)
                case .notDetermined:
                    guard self.mayAskForPermission else { self.posted[index].outcome = "not-asked"; return }
                    // The first prompt that needs a notice is the moment to ask.
                    center.requestAuthorization(options: [.alert]) { granted, _ in
                        DispatchQueue.main.async {
                            self.authorization = granted ? "authorized" : "denied"
                            if granted { self.add(index, session, title, body, center) } else { self.posted[index].outcome = "denied" }
                        }
                    }
                default: self.posted[index].outcome = "denied"
                }
            }
        }
    }

    private func add(_ index: Int, _ session: UInt64, _ title: String, _ body: String, _ center: UNUserNotificationCenter) {
        let c = UNMutableNotificationContent()
        c.title = title
        c.body = body
        c.userInfo = ["session": NSNumber(value: session)]
        c.threadIdentifier = "muya-session-\(session)"
        center.add(UNNotificationRequest(identifier: "perm-\(session)", content: c, trigger: nil)) { [weak self] err in
            DispatchQueue.main.async { self?.posted[index].outcome = err == nil ? "delivered" : "error" }
        }
    }

    /// A click opens the agent that asked. If Muya is already in view, the request card is enough.
    func backgroundAsk(_ request: OperatorRequest) {
        guard let agent = request.owner else { return }
        background("Background agent needs permission", request.title + ".", agent: agent, id: "background-" + request.id)
    }
    /// A crew is finished, or cannot go on alone.
    func crewNews(_ r: CrewRun) {
        background(r.state == .done ? "\(r.crew) is done" : "\(r.crew) needs you", r.state == .done ? String(r.goal.prefix(120)) : r.note, agent: "", id: "crew-\(r.id)")
    }
    private func background(_ title: String, _ body: String, agent: String, id: String) {
        guard !disabled, !NSApp.isActive || !NSApp.windows.contains(where: { $0.isVisible && !$0.isMiniaturized }) else { return }
        let index = posted.count
        posted.append((0, title, body, "pending"))
        guard let center else { posted[index].outcome = "no-bundle"; return }
        let add: @Sendable () -> Void = {
            let c = UNMutableNotificationContent()
            c.title = title; c.body = body; c.userInfo = ["background": agent]; c.threadIdentifier = "muya-background"
            center.add(UNNotificationRequest(identifier: id, content: c, trigger: nil))
        }
        let mayAsk = mayAskForPermission
        center.getNotificationSettings { settings in
            switch settings.authorizationStatus {
            case .authorized, .provisional, .ephemeral: add()
            case .notDetermined where mayAsk: center.requestAuthorization(options: [.alert]) { granted, _ in if granted { add() } }
            default: break
            }
        }
        posted[index].outcome = "handed-over"
    }

    var onUnlockStore: (() -> Void)?
    private var toldStoreWait = false

    func agentsWaitForStore(payload: String) {
        guard !disabled, let fields = (try? JSONSerialization.jsonObject(with: Data(payload.utf8))) as? [String: Any],
              let count = fields["agents"] as? Int, count > 0 else { return }
        // The daemon emits once per locked period; keep one notification for the group, not one per agent.
        toldStoreWait = true
        sendNotice(title: RequestLogic.storeWaitTitle(count), body: "Open Muya to unlock the Password Store.",
                   info: ["storeWait": "1"], id: "agents-wait-for-store", thread: "muya-background")
    }

    private func openStoreWait() {
        NSApp.activate(ignoringOtherApps: true)
        onUnlockStore?()
    }

    #if MUYA_TEST_HOOKS
    func debugClickStoreWait() -> Bool {
        guard toldStoreWait else { return false }
        openStoreWait(); return true
    }
    #endif

    private func sendNotice(title: String, body: String, info: [String: String], id: String, thread: String) {
        let index = posted.count
        posted.append((0, title, body, "pending"))
        guard let center else { posted[index].outcome = "no-bundle"; return }
        let send: @Sendable () -> Void = {
            let content = UNMutableNotificationContent()
            content.title = title; content.body = body; content.userInfo = info; content.threadIdentifier = thread
            center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
        }
        let canAsk = mayAskForPermission
        center.getNotificationSettings { settings in
            switch settings.authorizationStatus {
            case .authorized, .provisional, .ephemeral: send()
            case .notDetermined where canAsk: center.requestAuthorization(options: [.alert]) { granted, _ in if granted { send() } }
            default: break
            }
        }
        posted[index].outcome = "handed-over"
    }

    /// Set by the main window: opens the Agents page at the agent, if named.
    var onOpenBackground: ((String) -> Void)?

    /// Set by the main window: opens Agents › Configuration at a proposal. It opens no review.
    var onOpenProposal: ((String) -> Void)?
    private var proposal = ""

    /// An agent proposed a model provider, added one, or tried to. The notice carries its name, who, and the server; no other text of the agent.
    func modelProvider(_ event: String, payload: String) {
        guard !disabled, let data = payload.data(using: .utf8), let fields = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let name = fields["name"] as? String else { return }
        let session = fields["session"] as? String ?? "An agent", server = fields["server"] as? String ?? ""
        let title: String, body: String, id: String
        switch event {
        case "muya://model-provider-proposed":
            guard let given = fields["id"] as? String else { return }
            (title, body, id) = ("Model provider proposed", AgentConfigLogic.proposalNotice(name), given)
        case "muya://model-provider-added":
            guard let given = fields["id"] as? String else { return }
            (title, body, id) = ("Model provider added", AgentConfigLogic.addedNotice(name: name, session: session, server: server), given)
        case "muya://model-provider-attempt":
            // Nothing was stored, so a click only opens the page.
            (title, body, id) = ("Model provider not added", AgentConfigLogic.attemptNotice(name: name, session: session, server: server), "attempt-\(UUID().uuidString)")
        default: return
        }
        proposal = id
        let index = posted.count
        posted.append((0, title, body, "pending"))
        guard let center else { posted[index].outcome = "no-bundle"; return }
        let add: @Sendable () -> Void = {
            let c = UNMutableNotificationContent()
            c.title = title; c.body = body; c.userInfo = ["modelProvider": id]; c.threadIdentifier = "muya-model-provider"
            center.add(UNNotificationRequest(identifier: "model-provider-\(id)", content: c, trigger: nil))
        }
        let mayAsk = mayAskForPermission
        center.getNotificationSettings { settings in
            switch settings.authorizationStatus {
            case .authorized, .provisional, .ephemeral: add()
            case .notDetermined where mayAsk: center.requestAuthorization(options: [.alert]) { granted, _ in if granted { add() } }
            default: break
            }
        }
        posted[index].outcome = "handed-over"
    }

    /// The last proposal's click (debug socket).
    func debugClickProposal() -> Bool {
        guard !proposal.isEmpty else { return false }
        openProposal(proposal)
        return true
    }
    private func openProposal(_ id: String) { NSApp.activate(ignoringOtherApps: true); onOpenProposal?(id) }

    var onOpenGatewayRequest: ((OperatorRequest.Kind, String) -> Void)?
    var onOpenApprovedServer: ((String) -> Void)?
    var onRuleApproved: ((String) -> Void)?
    private var lastGatewayRequest: [String: String] = [:]

    private func openGatewayRequest(_ info: [String: String]) -> Bool {
        if let server = info["gatewayApproved"] {
            NSApp.activate(); onOpenApprovedServer?(server); return true
        }
        if let call = info["gatewayCall"], !call.isEmpty {
            NSApp.activate(); onOpenGatewayRequest?(.call, call); return true
        }
        if let server = info["gatewayRequest"] {
            NSApp.activate(); onOpenGatewayRequest?(.server, server); return true
        }
        return false
    }

    #if MUYA_TEST_HOOKS
    func debugClickGatewayRequest() -> Bool { openGatewayRequest(lastGatewayRequest) }
    #endif

    func gateway(_ event: String, payload: String) {
        guard !disabled, let data = payload.data(using: .utf8),
              let fields = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let server = fields["server"] as? String else { return }
        // The operator's own tool settings (alias, description, Enabled, Ask every time) changed: the Tools tab reloads, and nothing
        // is said about a definition an agent or server changed. A call that waited for the operator was answered or lapsed: the
        // pending list reloads. Neither is news worth a banner or a system notification.
        if event == "muya://gateway-tool-changed", fields["policy"] as? Bool == true {
            NotificationCenter.default.post(name: .gatewayNotice, object: nil, userInfo: ["policy": true, "server": server])
            return
        }
        if event == "muya://gateway-call-resolved" {
            NotificationCenter.default.post(name: .gatewayNotice, object: nil, userInfo: ["callResolved": fields["id"] as? String ?? "", "server": server])
            return
        }
        let body: String
        var banner = true
        var click: [String: String] = [:]
        var arrival: String?
        let name = RequestLogic.displayName(server)
        switch event {
        case "muya://gateway-call-pending":
            // The pending list shows the call itself; a banner would outlive the answer. The system notification still tells the operator.
            let tool = fields["tool"] as? String ?? "a tool"
            body = "A call to \(name).\(RequestLogic.displayName(tool)) waits for your approval. Approve or deny it in the request card, or open the call on the MCP page."
            if let id = fields["id"] as? String { click["gatewayCall"] = id; arrival = "call:" + id }
            banner = false
        case "muya://gateway-auth-expiry":
            body = fields["level"] as? String == "seven_days" ? "\(server) expires in seven days." : "\(server) expires within one day."
        case "muya://gateway-authenticated": body = "\(server) signed in."
        case "muya://gateway-auth-expired": body = "\(server)'s login expired."
        case "muya://gateway-login-needed": body = "\(server) needs login."
        case "muya://gateway-tool-changed": body = "\(server) updated the definition of \(fields["tool"] as? String ?? "a tool")."
        case "muya://gateway-server-error": body = "\(server) stopped after repeated failures."
        case "muya://gateway-agent-added", "muya://gateway-agent-updated":
            let added = event == "muya://gateway-agent-added"
            let pending = fields["approvalNeeded"] as? Bool ?? added
            // An automatically approved add already had a rule-approved notice.
            if added && !pending { return }
            click[pending ? "gatewayRequest" : "gatewayApproved"] = server
            if pending { arrival = "server:" + server }
            body = RequestLogic.serverChangeNotice(name: name, added: added, approvalNeeded: pending)
        case "muya://gateway-rule-approved":
            guard let host = fields["host"] as? String else { return }
            click["gatewayApproved"] = server
            body = "MCP server \(name) was approved by your rule for \(RequestLogic.visibleFact(host))."
            onRuleApproved?(body)
            NotificationCenter.default.post(name: .gatewayRulesChanged, object: nil)
        case "muya://gateway-agent-removed": body = "An agent removed the MCP server \(server)."
        default: return
        }
        var notice = banner ? ["body": body] : ["callPending": fields["id"] as? String ?? "", "server": server]
        notice["requestArrived"] = arrival
        if !click.isEmpty { lastGatewayRequest = click }
        NotificationCenter.default.post(name: .gatewayNotice, object: nil, userInfo: notice)
        guard event != "muya://gateway-authenticated" else { return }
        sendNotice(title: "MCP Gateway", body: body, info: click,
                   id: "gateway-\(click["gatewayCall"] ?? server)-\(event)", thread: "muya-gateway")
    }

    private static func name(_ s: UNAuthorizationStatus) -> String {
        switch s {
        case .notDetermined: return "notDetermined"
        case .denied: return "denied"
        case .authorized: return "authorized"
        case .provisional: return "provisional"
        case .ephemeral: return "ephemeral"
        @unknown default: return "unknown"
        }
    }

    /// A click on a notification (or the debug socket's `notify-click`): bring the window forward and select that session.
    func focus(session id: UInt64) {
        NSApp.activate()
        if let w = NSApp.windows.first(where: { $0.canBecomeMain }) { w.makeKeyAndOrderFront(nil) }
        if let s = store?.sessions.first(where: { $0.id == id }) { store?.select(s) }
    }

    /// A link from the helper can arrive while the app is still starting and has not listed its sessions yet: retry for 5 s.
    func focusWhenListed(session id: UInt64, tries: Int = 20) {
        if store?.sessions.contains(where: { $0.id == id }) == true { focus(session: id); return }
        guard tries > 0 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { [weak self] in self?.focusWhenListed(session: id, tries: tries - 1) }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void) {
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier else { done(); return }
        let info = response.notification.request.content.userInfo
        let id = (info["session"] as? NSNumber)?.uint64Value, background = info["background"] as? String
        let proposed = info["modelProvider"] as? String, waitsForStore = info["storeWait"] != nil
        let request = ["gatewayRequest": info["gatewayRequest"] as? String, "gatewayCall": info["gatewayCall"] as? String,
                       "gatewayApproved": info["gatewayApproved"] as? String].compactMapValues { $0 }
        DispatchQueue.main.async {
            if waitsForStore { self.openStoreWait(); done(); return }
            if self.openGatewayRequest(request) { done(); return }
            if let proposed { self.openProposal(proposed) } else if let id { self.focus(session: id) } else if let background { NSApp.activate(ignoringOtherApps: true); self.onOpenBackground?(background) }
            done()
        }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void) {
        done([.banner, .list])
    }

    // MARK: Test hooks (debug socket)

    /// "auth=… posted=N" and one line per notice: session, outcome, title, body.
    func debugState() -> String {
        var lines = ["auth=\(authorization) posted=\(posted.count) asks=\(mayAskForPermission)"]
        for p in posted { lines.append("\(p.session)\t\(p.outcome)\t\(p.title)\t\(p.body)") }
        return lines.joined(separator: "\n")
    }

    /// What the system lists as delivered for this app (needs notification permission; empty otherwise). Blocks the
    /// calling (main) thread for at most 3 s: the answer arrives on a private queue.
    func debugDelivered() -> String {
        guard let center else { return "no-bundle" }
        let sem = DispatchSemaphore(value: 0)
        nonisolated(unsafe) var rows: [String] = []
        center.getDeliveredNotifications { list in
            rows = list.map { "\($0.request.identifier)\t\($0.request.content.title)\t\($0.request.content.body)" }
            sem.signal()
        }
        if sem.wait(timeout: .now() + 3) == .timedOut { return "timeout" }
        return "delivered=\(rows.count)" + rows.map { "\n" + $0 }.joined()
    }
}

extension Notification.Name {
    static let gatewayRulesChanged = Notification.Name("MuyaGatewayRulesChanged")
    static let gatewayNotice = Notification.Name("MuyaGatewayNotice")
}
