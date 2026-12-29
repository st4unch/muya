// The content of the window (terminals and pages) with an open document on its right (docs/prd-side-viewer.md). `ViewerPlacement`
// decides whether the document is beside the content or over it; this view only carries it out.

import AppKit

final class ViewerSplit: HidingDividerSplit, NSSplitViewDelegate {
    private let content: NSView, viewer: ViewerPane, dock = NSView()
    private let coverBottom: NSLayoutYAxisAnchor
    private(set) var placement = ViewerPlacement.cover
    /// The document's share of the width. Only a drag of the divider changes it.
    private var share = 0.5
    private var arranging = false
    /// What the window was last told (`placeViewer`): the inspector follows a change of it.
    fileprivate var toldBeside = false

    /// `viewer` sits in `content` already (the cover place).
    init(content: NSView, viewer: ViewerPane, coverBottom: NSLayoutYAxisAnchor) {
        self.content = content; self.viewer = viewer; self.coverBottom = coverBottom
        super.init(frame: .zero)
        isVertical = true
        dividerStyle = .thin
        delegate = self
        addArrangedSubview(content)
        addArrangedSubview(dock)
        setHoldingPriority(.init(260), forSubviewAt: 1)
        dock.isHidden = true
    }
    required init?(coder: NSCoder) { fatalError() }

    override var dividerColor: NSColor { Theme.dynamic(.border) }

    /// Moves the viewer to its place. `above`: the view of the content it has to stay below when it covers.
    func place(_ p: ViewerPlacement, below above: NSView) {
        let hide = p == .cover || viewer.isHidden
        if dock.isHidden != hide {
            dock.isHidden = hide
            adjustSubviews()
            needsDisplay = true
        }
        guard p != placement else { return }
        placement = p
        viewer.removeFromSuperview()
        let host = p == .beside ? dock : content
        if p == .beside { dock.addSubview(viewer) } else { content.addSubview(viewer, positioned: .below, relativeTo: above) }
        NSLayoutConstraint.activate([
            viewer.topAnchor.constraint(equalTo: host.topAnchor), viewer.bottomAnchor.constraint(equalTo: p == .cover ? coverBottom : host.bottomAnchor),
            viewer.leadingAnchor.constraint(equalTo: host.leadingAnchor), viewer.trailingAnchor.constraint(equalTo: host.trailingAnchor),
        ])
    }

    override func adjustSubviews() {
        guard !arranging else { return super.adjustSubviews() }
        arranging = true; defer { arranging = false }
        super.adjustSubviews()
        if !dock.isHidden, bounds.width > 0 {
            setPosition(bounds.width - dividerThickness - ViewerPlacement.paneWidth(total: bounds.width - dividerThickness, share: share), ofDividerAt: 0)
        }
    }

    func splitView(_ s: NSSplitView, constrainMinCoordinate p: CGFloat, ofSubviewAt i: Int) -> CGFloat { min(ViewerPlacement.minPane, s.bounds.width / 2) }
    func splitView(_ s: NSSplitView, constrainMaxCoordinate p: CGFloat, ofSubviewAt i: Int) -> CGFloat { s.bounds.width - dividerThickness - min(ViewerPlacement.minPane, s.bounds.width / 2) }
    func splitView(_ s: NSSplitView, canCollapseSubview v: NSView) -> Bool { false }
    func splitViewDidResizeSubviews(_ n: Notification) {
        if !arranging, !dock.isHidden, bounds.width > 0, dock.frame.width > 100 { share = dock.frame.width / (bounds.width - dividerThickness) }
    }
}

extension MainController {
    /// A document is on screen next to the terminal or the board.
    var documentBeside: Bool { !viewer.isHidden && viewerSplit?.placement == .beside }

    /// Puts the open document where the screen has room for it. Cheap when nothing changes; called from `refreshFrame` and after a resize.
    func placeViewer() {
        guard let split = viewerSplit, let shared = split.superview else { return }
        let place = ViewerPlacement.decide(filesMode: filesMode, width: shared.bounds.width)
        split.place(viewer.isHidden ? split.placement : place, below: slashPopover)
        guard documentBeside != split.toldBeside else { return }
        split.toldBeside = documentBeside
        MainActor.assumeIsolated { delegate.panelPrefs?.windowSizeClassChanged() }
    }
}
