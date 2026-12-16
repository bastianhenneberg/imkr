import SwiftUI
import UIKit

/// The menu over marked text, as iOS shows it over marked text in a text
/// field (UIEditMenuInteraction): Copy, and Select All while not all is
/// marked; pointing at `place`, in the pane's points.
struct MarkMenu: Equatable, Sendable {
    let place: CGRect
    let canCopy: Bool
    let canSelectAll: Bool
}

/// What fingers do on a pane's text, read by UIKit's recognisers over it: a
/// drag (`onPan`, by how far), a pinch (`onPinch`, by how much and around
/// where), a double tap, a tap and a long press (where). The menu of marked
/// text (`menu`) is iOS's own edit menu, at the marking.
struct PaneTouch: UIViewRepresentable {
    var menu: MarkMenu?
    var onPan: (CGSize) -> Void
    var onPinch: (CGFloat, CGPoint) -> Void
    var onDoubleTap: () -> Void
    var onTap: (CGPoint) -> Void
    var onLongPress: (CGPoint) -> Void
    var onCopy: () -> Void
    var onSelectAll: () -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(self)
    }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.backgroundColor = .clear
        // The pane's text is read from the canvas under it.
        view.isAccessibilityElement = false
        let coordinator = context.coordinator
        let pan = UIPanGestureRecognizer(target: coordinator, action: #selector(Coordinator.panned))
        let pinch = UIPinchGestureRecognizer(target: coordinator, action: #selector(Coordinator.pinched))
        let double = UITapGestureRecognizer(target: coordinator, action: #selector(Coordinator.doubleTapped))
        double.numberOfTapsRequired = 2
        let tap = UITapGestureRecognizer(target: coordinator, action: #selector(Coordinator.tapped))
        tap.require(toFail: double)
        let long = UILongPressGestureRecognizer(target: coordinator, action: #selector(Coordinator.pressed))
        for recogniser in [pan, pinch, double, tap, long] as [UIGestureRecognizer] {
            recogniser.delegate = coordinator
            view.addGestureRecognizer(recogniser)
        }
        let menu = UIEditMenuInteraction(delegate: coordinator)
        view.addInteraction(menu)
        coordinator.menuInteraction = menu
        coordinator.view = view
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {
        context.coordinator.touch = self
        context.coordinator.show(menu)
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate, @MainActor UIEditMenuInteractionDelegate {
        var touch: PaneTouch
        weak var view: UIView?
        var menuInteraction: UIEditMenuInteraction?
        private var shown: MarkMenu?
        private var lastPan = CGPoint.zero
        private var lastScale: CGFloat = 1

        init(_ touch: PaneTouch) {
            self.touch = touch
        }

        @objc func panned(_ pan: UIPanGestureRecognizer) {
            let moved = pan.translation(in: pan.view)
            switch pan.state {
            case .began:
                lastPan = .zero
                fallthrough
            case .changed:
                touch.onPan(CGSize(width: moved.x - lastPan.x, height: moved.y - lastPan.y))
                lastPan = moved
            default:
                lastPan = .zero
            }
        }

        @objc func pinched(_ pinch: UIPinchGestureRecognizer) {
            switch pinch.state {
            case .began:
                lastScale = 1
                fallthrough
            case .changed:
                touch.onPinch(pinch.scale / lastScale, pinch.location(in: pinch.view))
                lastScale = pinch.scale
            default:
                lastScale = 1
            }
        }

        @objc func doubleTapped(_ tap: UITapGestureRecognizer) {
            touch.onDoubleTap()
        }

        @objc func tapped(_ tap: UITapGestureRecognizer) {
            touch.onTap(tap.location(in: tap.view))
        }

        @objc func pressed(_ press: UILongPressGestureRecognizer) {
            if press.state == .began { touch.onLongPress(press.location(in: press.view)) }
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            // A pinch moves the text as its fingers move.
            gestureRecognizer is UIPinchGestureRecognizer || otherGestureRecognizer is UIPinchGestureRecognizer
        }

        /// Shows `menu` at its place, moved as the place moves; none, the menu goes away.
        func show(_ menu: MarkMenu?) {
            guard menu != shown else { return }
            shown = menu
            guard let menu else {
                menuInteraction?.dismissMenu()
                return
            }
            // After SwiftUI's update: the view is in its window by then.
            Task { @MainActor [weak self] in
                guard let interaction = self?.menuInteraction, self?.shown == menu else { return }
                let configuration = UIEditMenuConfiguration(
                    identifier: "pane.marked", sourcePoint: CGPoint(x: menu.place.midX, y: menu.place.minY))
                interaction.presentEditMenu(with: configuration)
            }
        }

        func editMenuInteraction(
            _ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration,
            suggestedActions: [UIMenuElement]
        ) -> UIMenu? {
            var actions: [UIMenuElement] = []
            if shown?.canCopy == true {
                actions.append(
                    UIAction(title: String(localized: "Copy")) { [weak self] _ in self?.touch.onCopy() })
            }
            if shown?.canSelectAll == true {
                actions.append(
                    UIAction(title: String(localized: "Select All")) { [weak self] _ in self?.touch.onSelectAll() })
            }
            return UIMenu(children: actions)
        }

        func editMenuInteraction(
            _ interaction: UIEditMenuInteraction, targetRectFor configuration: UIEditMenuConfiguration
        ) -> CGRect {
            shown?.place ?? .null
        }
    }
}
