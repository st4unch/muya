import AppKit

extension MainController {
    func wireRequests() {
        MainActor.assumeIsolated {
            let center = store.background.requests
            requestsBar.onVisibilityChange = { [weak self] in self?.layoutRequestsBar() }
            backgroundPage.runsView.onDetailsChange = { [weak self] in self?.refreshRequestsBar() }
            center.unlockStore = { [weak self] in self?.unlockForWaitingAgents() }
            center.extraAction = { [weak self] request, action in
                if action == "alwaysAllow" { self?.confirmStandingApproval(request) }
            }
            center.review = { [weak self] request in self?.reviewRequest(request) }
            if !store.mockMode { center.connect(resourcesService) }
        }
        store.notifier.onOpenBackground = { [weak self] agent in
            MainActor.assumeIsolated {
                guard let self else { return }
                if self.window.isMiniaturized { self.window.deminiaturize(nil) }
                self.window.makeKeyAndOrderFront(nil)
                self.openBackgroundRequest(agent, whenListed: true)
            }
        }
        store.notifier.onUnlockStore = { [weak self] in
            MainActor.assumeIsolated { self?.unlockForWaitingAgents() }
        }
        store.notifier.onRuleApproved = { [weak self] body in
            MainActor.assumeIsolated {
                guard let self, self.currentPage !== self.mcpPage else { return }
                Toasts.center?.show(title: "MCP Gateway", message: body)
            }
        }
        store.notifier.onOpenApprovedServer = { [weak self] name in
            MainActor.assumeIsolated {
                guard let self else { return }
                if self.window.isMiniaturized { self.window.deminiaturize(nil) }
                self.window.makeKeyAndOrderFront(nil)
                self.showPage(self.mcpPage)
                self.mcpPage.mcpLayout?.select(.servers)
                self.mcpPage.serversView?.revealRequest(name)
            }
        }
        store.notifier.onOpenGatewayRequest = { [weak self] kind, target in
            MainActor.assumeIsolated { self?.openGatewayRequest(kind, target: target) }
        }
    }

    @MainActor func refreshRequestsBar() {
        let agent = currentPage === backgroundPage && !backgroundPage.isConfig ? backgroundPage.runsView.openAgentID : nil
        requestsBar.exclude(currentPage === mcpPage ? [.server, .call] : [], agent: agent)
        layoutRequestsBar()
    }

    @MainActor private func layoutRequestsBar() {
        let isPage = currentPage != nil || filesMode
        let inset = isPage && !requestsBar.isHidden
        if requestsBarControl?.isActive == isPage {
            if isPage { requestsBarControl?.isActive = false; requestsBarPage?.isActive = true }
            else { requestsBarPage?.isActive = false; requestsBarControl?.isActive = true }
        }
        if pageBottomFull?.isActive == inset {
            if inset { pageBottomFull?.isActive = false; pageBottomInset?.isActive = true }
            else { pageBottomInset?.isActive = false; pageBottomFull?.isActive = true }
        }
    }

    @MainActor private func reviewRequest(_ request: OperatorRequest) {
        switch request.kind {
        case .server, .call:
            showPage(mcpPage)
            revealGatewayRequest(request)
        case .ask, .tools:
            openBackgroundRequest(request.owner ?? "")
        case .store: unlockForWaitingAgents()
        case .provider:
            showPage(backgroundPage)
            backgroundPage.showProposal(request.target, review: true)
        }
    }

    @MainActor private func openBackgroundRequest(_ agent: String, whenListed: Bool = false) {
        showPage(backgroundPage)
        backgroundPage.showView(0)
        if !agent.isEmpty { backgroundPage.runsView.reveal("agent:" + agent, whenListed: whenListed) }
    }

    /// Also the Unlock button of the strip at the bottom of the Control page.
    @MainActor func unlockForWaitingAgents() {
        if window.isMiniaturized { window.deminiaturize(nil) }
        window.makeKeyAndOrderFront(nil)
        guard window.attachedSheet == nil else { return }
        VaultUnlock.run(over: window, store: store) { [weak self] in
            self?.store.background.load()
            // Only an open store says which entries a request names, and that is part of what is approved.
            self?.store.background.requests.load()
            NotificationCenter.default.post(name: .gatewayRulesChanged, object: nil)
        }
    }

    @MainActor private func confirmStandingApproval(_ request: OperatorRequest) {
        let center = store.background.requests
        guard window.attachedSheet == nil, let scope = request.standingScope, center.canAlwaysAllow(request) else { return }
        center.standingConfirmation = AskSheet(title: "Approve and always allow", message: scope.confirmation,
            confirm: "Approve and always allow", scrollLongMessage: true, explicitConfirm: true) { [weak center] in
                guard let center else { return }
                guard center.canAlwaysAllow(request) else {
                    Toasts.center?.show(title: "The request changed", message: "Review it again before approving.")
                    return
                }
                center.answer(request, allow: true, standing: true)
            }
        center.standingConfirmation?.onClosed = { [weak center] in center?.standingConfirmation = nil }
        center.standingConfirmation?.present(on: window)
    }

    @MainActor private func openGatewayRequest(_ kind: OperatorRequest.Kind, target: String) {
        window.makeKeyAndOrderFront(nil)
        showPage(mcpPage)
        let center = store.background.requests
        center.load { [weak self, weak center] serversRead, callsRead in
            guard let self, currentPage === mcpPage else { return }
            guard kind == .server ? serversRead : callsRead else {
                Toasts.center?.show(title: "Could not check the request", message: "Try opening the MCP page again.")
                return
            }
            if let request = center?.request("\(kind.rawValue):\(target)") { revealGatewayRequest(request) }
            else { Toasts.center?.show(title: "Request already answered", message: "This request is no longer waiting for an answer.") }
        }
    }

    @MainActor private func revealGatewayRequest(_ request: OperatorRequest) {
        if request.kind == .server {
            mcpPage.mcpLayout?.select(.servers)
            mcpPage.serversView?.revealRequest(request.target)
        } else if request.kind == .call {
            mcpPage.pendingApprovals.reveal(request.id)
        }
    }
}
