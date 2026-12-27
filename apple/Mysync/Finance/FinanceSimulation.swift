import SwiftUI

struct FinanceSimulation: View {
    @ObservedObject var finance: FinanceModel
    let totals: FinanceTotals

    var body: some View {
        Section("Projected balance") {
            let currency = finance.plan.currency
            Text(totals.scenario.result(currency)).font(.title2.bold()).foregroundStyle(Color.mysync)
            ProjectionChart(totals: totals, years: finance.plan.years, comparison: true)
            LabeledContent("Current plan", value: totals.baseline.result(currency)).foregroundStyle(.orange)
        }
        Section("Assumptions") {
            Stepper("Years: \(finance.plan.years)", value: $finance.plan.years, in: 1...60)
            assumption("Annual return", $finance.plan.growth, -10...20)
            assumption("Inflation", $finance.plan.inflation, 0...15)
            assumption("Recurring spending", $finance.plan.spending, 0...200, step: 5)
            Button("Reset simulation") { finance.plan = FinancePlan(currency: finance.plan.currency) }
        }
        Text("Turn off individual items to leave them out of your simulation. This does not edit your records.")
            .font(.footnote).foregroundStyle(.secondary)
        ForEach(["Income", "Expense", "Account", "Investment"], id: \.self) { kind in
            let rows = finance.report.rows.filter { $0.entry.kind == kind }
            if !rows.isEmpty {
                Section(kind) {
                    ForEach(rows) { row in
                        Toggle(isOn: included(row.id)) {
                            Text(row.entry.name)
                            let value = row.entry.total.formatted(.currency(code: row.entry.currency))
                            Text(row.entry.payment ? value + " · " + row.entry.frequency : value)
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        Text("Both projections assume constant returns and inflation. Income and one-time costs stay fixed. Recurring costs rise with inflation. Monthly surpluses stay in cash. Shortages draw on cash first, then investments. No taxes, fees, volatility or currency changes are modeled.")
            .font(.footnote).foregroundStyle(.secondary)
    }

    private func included(_ id: String) -> Binding<Bool> {
        Binding(get: { !finance.plan.excluded.contains(id) }, set: { enabled in
            if enabled { finance.plan.excluded.remove(id) }
            else { finance.plan.excluded.insert(id) }
        })
    }

    private func assumption(_ name: String, _ value: Binding<Double>, _ range: ClosedRange<Double>, step: Double = 0.5) -> some View {
        VStack {
            LabeledContent(name, value: value.wrappedValue.formatted() + "%")
            Slider(value: value, in: range, step: step).accessibilityLabel(Text(name))
        }
    }
}
