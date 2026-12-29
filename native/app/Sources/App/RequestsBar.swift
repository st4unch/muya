import AppKit

@MainActor
final class RequestsBar: RequestsList, SupplementalKeyArea {
    init(center: RequestCenter) { super.init(center: center, place: .bar) }
    required init?(coder: NSCoder) { fatalError() }
}
