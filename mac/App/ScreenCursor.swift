// SPDX-License-Identifier: GPL-2.0-or-later
import CoreGraphics

/// Decides when the Mac pointer should be hidden over a guest screen so the guest's software
/// cursor is not shown underneath a second macOS cursor.
nonisolated enum ScreenCursor {
    /// Width of the inner window border where AppKit handles resize cursors and window resizing.
    static let resizeEdgeMargin: CGFloat = 4

    /// Where the aspect-fitted guest picture sits inside a view of `viewSize`.
    static func pictureRect(in viewSize: CGSize, pictureSize: (width: Int, height: Int)) -> CGRect {
        guard viewSize.width > 0, viewSize.height > 0, pictureSize.width > 0, pictureSize.height > 0 else {
            return .zero
        }
        let picWidth = CGFloat(pictureSize.width)
        let picHeight = CGFloat(pictureSize.height)
        let scale = min(viewSize.width / picWidth, viewSize.height / picHeight)
        let width = picWidth * scale
        let height = picHeight * scale
        return CGRect(
            x: (viewSize.width - width) / 2,
            y: (viewSize.height - height) / 2,
            width: width,
            height: height
        )
    }

    /// Whether the Mac's cursor should be hidden at `point` (in flipped view coordinates).
    static func shouldHideHostCursor(
        guestDrawsCursor: Bool,
        showing: Bool,
        keyWindow: Bool,
        liveResizing: Bool,
        pointerInside: Bool,
        fullScreen: Bool,
        point: CGPoint,
        viewSize: CGSize,
        pictureSize: (width: Int, height: Int)?
    ) -> Bool {
        guard guestDrawsCursor, showing, keyWindow, !liveResizing, pointerInside, let pictureSize else {
            return false
        }
        let rect = pictureRect(in: viewSize, pictureSize: pictureSize)
        guard rect.contains(point) else {
            return false
        }
        if !fullScreen {
            if point.x < resizeEdgeMargin
                || point.x > viewSize.width - resizeEdgeMargin
                || point.y > viewSize.height - resizeEdgeMargin
            {
                return false
            }
        }
        return true
    }
}
