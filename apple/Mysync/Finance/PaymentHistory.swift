import Charts
import MysyncCore
import SwiftUI

struct PaymentHistory: View {
    @ObservedObject var finance: FinanceModel
    let row: FinanceRow
    @Binding var amount: String
    @State private var editing: FinanceRow?

    private var entries: [FinanceRow] {
        finance.report.rows.filter { $0.entry.paymentId == row.id }.sorted { $0.entry.date > $1.entry.date }
    }

    private func money(_ value: Double) -> String {
        value.formatted(.currency(code: row.entry.currency))
    }

    var body: some View {
        Section("History") {
            if let history = finance.report.rows.first(where: { $0.id == row.id })?.history {
                LabeledContent("Saved plan per month", value: money(history.monthly))
                if let average = history.average {
                    LabeledContent("Historical average", value: money(average))
                    if row.entry.amount > 0 {
                        let difference = average / row.entry.amount - 1
                        LabeledContent("Difference from plan", value: difference.formatted(.percent.precision(.fractionLength(1))))
                    }
                    Button("Use historical average") { amount = financeNumberText(average) }
                }
                if !history.periods.isEmpty {
                    Chart {
                        ForEach(Array(history.periods.prefix(6).reversed()), id: \.start) { period in
                            BarMark(x: .value("Period beginning", period.start), y: .value("Total", period.amount))
                                .foregroundStyle(Color.mysync.opacity(period.complete ? 1 : 0.4))
                        }
                        RuleMark(y: .value("Saved plan", row.entry.amount)).foregroundStyle(.orange)
                    }
                    .chartXAxis(.hidden)
                    .frame(height: 110)
                    Text("Recent totals and saved plan (orange)").font(.caption).foregroundStyle(.secondary)
                    ForEach(Array(history.periods.prefix(6)), id: \.start) { period in
                        LabeledContent(period.start + (period.complete ? "" : " · current"), value: money(period.amount))
                            .font(.caption)
                    }
                }
            }
            Text("Only completed periods with entries count towards the average. Enter 0 for a period with no spending or income.")
                .font(.footnote).foregroundStyle(.secondary)
            Button("Add history entry") {
                var item = FinanceRow.draft("History", currency: row.entry.currency)
                item.entry.paymentId = row.id
                editing = item
            }
            ForEach(entries) { item in
                Button { editing = item } label: {
                    HStack {
                        VStack(alignment: .leading) {
                            Text(item.entry.name.isEmpty ? "Manual entry" : item.entry.name)
                            Text(item.entry.date + (item.entry.applePay == nil ? " · Manual" : " · Apple Pay"))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(money(item.entry.amount)).monospacedDigit()
                    }
                }.buttonStyle(.plain)
            }
        }
        .sheet(item: $editing) { item in FinanceEditor(finance: finance, row: item) }
    }
}
