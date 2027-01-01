import SwiftUI

/// `content` beside a thin edge of `color`.
struct Edged<Content: View>: View {
    let color: Color
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 2) { content }
            .padding(.leading, 15)
            .overlay(alignment: .leading) {
                Rectangle().fill(color).frame(width: 3)
            }
    }
}
