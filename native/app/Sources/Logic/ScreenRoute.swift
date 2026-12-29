// Which screen of the terminal area is up (src/App.tsx view state): the terminals, the rail's Files mode (a mode of the terminal area, not a page),
// or exactly one page. Pure so every rail transition is unit-tested pairwise (Tests/SidebarTests.swift); MainController applies it.
// Rule the old code broke: Files -> Control left the Files screen up because the route was only re-applied when the *page* changed.

import Foundation

public struct RailTarget: RawRepresentable, Equatable, CaseIterable, Sendable {
    public let rawValue: String
    public init?(rawValue: String) {
        guard let target = Self.offered.first(where: { $0.rawValue == rawValue }) else { return nil }
        self = target
    }
    init(title: String) { rawValue = title }

    public static let control = Self(title: "Control")
    public static let files = Self(title: "Files")
    public static let sessions = Self(title: "Sessions")
    public static let agents = Self(title: "Agents")
    public static let kanban = Self(title: "Kanban")
    public static let resources = Self(title: "Resources")
    public static let ssh = Self(title: "SSH")
    public static let schedules = Self(title: "Schedules")
    public static let mcp = Self(title: "MCP")
    public static let allCases: [Self] = [.control, .files, .sessions, .agents, .kanban, .resources, .ssh, .schedules, .mcp]
    static var offered: [Self] { allCases + LabsLogic.railTargets }
}

public struct ScreenRoute: Equatable, Sendable {
    /// nil = the terminal area (Control or Files mode), else the page shown over it.
    public var page: String?
    public var filesMode: Bool

    public static let control = ScreenRoute(page: nil, filesMode: false)

    /// The route after the rail item is clicked.
    public static func afterRail(_ item: RailTarget) -> ScreenRoute {
        switch item {
        case .control: return ScreenRoute(page: nil, filesMode: false)
        case .files: return ScreenRoute(page: nil, filesMode: true)
        case .kanban: return ScreenRoute(page: "queue", filesMode: false)   // Queue, Branches and Kanban are tabs of one page
        default: return ScreenRoute(page: item.rawValue.lowercased(), filesMode: false)
        }
    }

    /// Which views must be visible for this route: the Files screen only in Files mode without a page, never together with a page.
    public var filesScreenVisible: Bool { filesMode && page == nil }
    /// "No file open" is the Files screen's EMPTY state: it must go the moment the viewer shows a file, or it covers it
    /// (the viewer and this view fill the same area). Operator report, 2026-11-26: a file opened and the screen still said
    /// "No file open".
    public func filesEmptyStateVisible(fileOpen: Bool) -> Bool { filesScreenVisible && !fileOpen }
    public func pageVisible(_ name: String) -> Bool { page == name }
    /// The rail highlight.
    public func railActive() -> RailTarget {
        guard let page else { return filesMode ? .files : .control }
        switch page {
        case "queue": return .kanban
        case "mcp": return .mcp
        default: return RailTarget(rawValue: page.prefix(1).uppercased() + page.dropFirst()) ?? (page == "ssh" ? .ssh : .control)
        }
    }
}

/// Where an open document goes: over the content (the Files screen, or no room for two panes) or beside it, on the right.
public enum ViewerPlacement: Equatable, Sendable {
    case cover, beside
    /// Neither pane gets narrower than this.
    public static let minPane = 320.0
    /// Below this window width the inspector makes room for a document beside the terminal.
    public static let inspectorWindow = 1700.0

    /// `width`: what the content and the document share.
    public static func decide(filesMode: Bool, width: Double) -> ViewerPlacement { filesMode || width < minPane * 2 + 1 ? .cover : .beside }
    /// The document's width for the share the user chose, so that both panes keep their minimum.
    public static func paneWidth(total: Double, share: Double) -> Double { min(max(total * share, minPane), max(total - minPane, minPane)) }
}
