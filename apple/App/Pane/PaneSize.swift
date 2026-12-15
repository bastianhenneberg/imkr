import CoreGraphics
import ImkrCore

/// The columns and rows of `cell`-sized characters that fit `area`: the
/// size a pane takes on this device. Never below what the machine accepts
/// (20 columns, 5 rows): it would widen it anyway (Android: phoneFit).
enum PaneSize {
    static let minCols: UInt16 = 20
    static let minRows: UInt16 = 5
    static let max: UInt16 = 500

    static func fit(area: CGSize, cell: CGSize) -> PaneFit {
        PaneFit(cols: count(area.width, cell.width, min: minCols), rows: count(area.height, cell.height, min: minRows))
    }

    private static func count(_ length: Double, _ step: Double, min: UInt16) -> UInt16 {
        let fitting = step > 0 ? (length / step).rounded(.down) : 0
        return UInt16(Swift.min(Swift.max(fitting, Double(min)), Double(max)))
    }
}
