// A row that breaks: an explanation's source chips, a card's buttons, a quote's source and the link that
// opens it.

import SwiftUI

/// Its parts left to right, each at its full width and on one baseline, and the next one on a new line
/// when the row is full. A part wider than the row gets the row's width: its text wraps, or its title
/// truncates.
struct ChipFlow: Layout {
    var spacing: CGFloat

    /// How wide and high each part wants to be, asked once however often the row is measured.
    struct Cache {
        var ideal: [CGSize]
    }

    func makeCache(subviews: Subviews) -> Cache {
        Cache(ideal: subviews.map { $0.sizeThatFits(.unspecified) })
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout Cache) -> CGSize {
        let rows = rows(subviews, ideal: cache.ideal, width: proposal.width ?? .infinity)
        let width = rows.map(\.width).max() ?? 0
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(0, rows.count - 1))
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout Cache) {
        var y = bounds.minY
        for row in rows(subviews, ideal: cache.ideal, width: bounds.width) {
            var x = bounds.minX
            for part in row.parts {
                subviews[part.index].place(
                    at: CGPoint(x: x, y: y + row.baseline - part.baseline), proposal: ProposedViewSize(part.size)
                )
                x += part.size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Part {
        var index: Int
        var size: CGSize
        /// From its top to its first line of text.
        var baseline: CGFloat
    }

    private struct Row {
        var parts: [Part] = []
        var width: CGFloat = 0
        var baseline: CGFloat = 0
        /// Below the baseline.
        var below: CGFloat = 0
        var height: CGFloat { baseline + below }
    }

    /// A part's size: what it wants, else (wider than the row) measured at the row's width.
    private func size(of subview: LayoutSubview, ideal: CGSize, within width: CGFloat) -> CGSize {
        guard ideal.width > width, width.isFinite else { return ideal }
        let fitted = subview.sizeThatFits(ProposedViewSize(width: width, height: nil))
        return CGSize(width: min(fitted.width, width), height: fitted.height)
    }

    private func rows(_ subviews: Subviews, ideal: [CGSize], width: CGFloat) -> [Row] {
        var rows: [Row] = []
        var row = Row()
        for index in subviews.indices {
            let size = size(of: subviews[index], ideal: ideal[index], within: width)
            if !row.parts.isEmpty, row.width + spacing + size.width > width {
                rows.append(row)
                row = Row()
            }
            let baseline = subviews[index].dimensions(in: ProposedViewSize(size))[VerticalAlignment.firstTextBaseline]
            row.width += (row.parts.isEmpty ? 0 : spacing) + size.width
            row.baseline = max(row.baseline, baseline)
            row.below = max(row.below, size.height - baseline)
            row.parts.append(Part(index: index, size: size, baseline: baseline))
        }
        if !row.parts.isEmpty { rows.append(row) }
        return rows
    }
}
