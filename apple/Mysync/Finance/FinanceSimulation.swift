import MysyncCore
import SwiftUI

struct FinanceSimulation: View {
    @ObservedObject var finance: FinanceModel
    let totals: FinanceTotals
    @State private var monthlyDraw = ""
    @State private var invalidDraw = false

    private var loans: [FinanceRow] {
        finance.report.rows.filter { $0.entry.loan != nil && !finance.plan.excluded.contains($0.id) }
    }

    private var currency: String { finance.plan.currency }

    var body: some View {
        Section("Projected net worth") {
            Text(totals.scenario.result(currency)).font(.title2.bold()).foregroundStyle(Color.mysync)
            ProjectionChart(totals: totals, years: finance.plan.years, comparison: true)
            LabeledContent("Current plan", value: totals.baseline.result(currency)).foregroundStyle(.orange)
        }
        if !loans.isEmpty {
            loanResult(totals.scenario)
            borrowing
        }
        Section("Assumptions") {
            Stepper("Years: \(finance.plan.years)", value: $finance.plan.years, in: 1...60)
                .onChange(of: finance.plan.years) { years in
                    finance.plan.shockMonth = min(finance.plan.shockMonth, years * 12)
                }
            assumption("Annual return", $finance.plan.growth, -10...20)
            assumption("Inflation", $finance.plan.inflation, 0...15)
            assumption("Recurring spending", $finance.plan.spending, 0...200, step: 5)
            assumption("Market drop", $finance.plan.shock, 0...100, step: 5)
            if finance.plan.shock > 0 {
                Stepper("Month of drop: \(finance.plan.shockMonth)", value: $finance.plan.shockMonth,
                        in: 1...(finance.plan.years * 12))
            }
            if loans.contains(where: { $0.entry.loan?.variable == true }) {
                assumption("Variable rate change", $finance.plan.rateShift, -5...15, step: 0.25, unit: " pp")
            }
            Button("Reset simulation") {
                monthlyDraw = ""
                invalidDraw = false
                finance.plan = FinancePlan(currency: currency)
            }
        }
        Text("Turn off any item to leave it out. Accounts control cash only. Linked investments have their own switches.")
            .font(.footnote).foregroundStyle(.secondary)
        ForEach(["Income", "Expense", "Account", "Investment", "Loan"], id: \.self) { kind in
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
        Text("Both plans use the same annual return and inflation. Market drops and rate changes apply only to the simulation. Income and one-time costs stay fixed. Recurring expenses rise with inflation. Surpluses stay in cash. Unfunded costs draw on cash, then investments. No taxes, fees or currency changes are modeled.")
            .font(.footnote).foregroundStyle(.secondary)
    }

    @ViewBuilder private var borrowing: some View {
        let choices = loans.filter { $0.entry.loan?.kind == "Lombard" }
        if !choices.isEmpty {
            Section("Fund living costs") {
                Picker("Source", selection: Binding(get: { finance.plan.funding }, set: selectLoan)) {
                    Text("Cash and investments").tag("")
                    ForEach(choices) { row in Text(row.entry.name).tag(row.id) }
                }
                if let row = choices.first(where: { $0.id == finance.plan.funding }) {
                    LabeledContent("Monthly draw (\(row.entry.currency))") {
                        TextField("Auto", text: $monthlyDraw)
                            .keyboardType(.decimalPad).multilineTextAlignment(.trailing)
                    }
                    .onAppear {
                        if finance.plan.draw > 0 { monthlyDraw = financeNumberText(finance.plan.draw) }
                    }
                    .onChange(of: monthlyDraw) { text in
                        guard let value = text.isEmpty ? 0.0 : financeNumber(text), (0...1e15).contains(value) else {
                            invalidDraw = true
                            return
                        }
                        invalidDraw = false
                        finance.plan.draw = value
                    }
                    if invalidDraw {
                        Text("Enter a positive draw without grouping. Using the last valid amount.").foregroundStyle(.orange)
                    }
                    Text("Leave blank or enter 0 to borrow only after cash runs out. Fixed draws start in month one.")
                        .font(.footnote).foregroundStyle(.secondary)
                    Toggle("Capitalise interest when due", isOn: Binding(get: {
                        finance.plan.capitalise ?? row.entry.loan?.capitalise ?? false
                    }, set: { finance.plan.capitalise = $0 }))
                }
            }
        }
    }

    private func selectLoan(_ id: String) {
        monthlyDraw = ""
        invalidDraw = false
        finance.plan.funding = id
        finance.plan.draw = 0
        finance.plan.capitalise = nil
    }

    private func metric(_ label: String, _ amount: Double) -> some View {
        LabeledContent(label, value: amount.formatted(.currency(code: currency)))
    }

    private func loanResult(_ p: Projection) -> some View {
        Section("Projected loans") {
            metric("Debt at end", p.debt)
            metric("Total drawn", p.drawn)
            metric("New interest", p.interest)
            metric("Capitalised", p.capitalised)
            metric("Available credit", p.available)
            if let ltv = p.ltv {
                LabeledContent("Selected loan LTV", value: ltv.formatted(.number.precision(.fractionLength(1))) + "%")
            }
            if let limited = p.limited { Text("Draw limited in month \(limited)").foregroundStyle(.orange) }
            if let call = p.firstCall {
                Text("First margin call in month \(call.month) · \(call.name)").foregroundStyle(.orange)
                if let ltv = call.ltv {
                    LabeledContent("LTV at call", value: ltv.formatted(.number.precision(.fractionLength(1))) + "%")
                }
                metric("Required cash repayment", call.repayment)
                LabeledContent("Margin calls", value: String(p.calls))
                metric("Total forced sales", p.forcedSales)
            } else {
                Text("No margin calls projected")
            }
            Text("Draws stop at the credit or LTV limit. Interest above the credit limit is paid in cash. A margin call uses available cash first, then sells unpledged and finally pledged investments to restore the limit.")
                .font(.footnote).foregroundStyle(.secondary)
        }
    }

    private func included(_ id: String) -> Binding<Bool> {
        Binding(get: { !finance.plan.excluded.contains(id) }, set: { enabled in
            if enabled { finance.plan.excluded.remove(id) }
            else {
                if finance.plan.funding == id { selectLoan("") }
                finance.plan.excluded.insert(id)
            }
        })
    }

    private func assumption(_ name: String, _ value: Binding<Double>, _ range: ClosedRange<Double>,
                            step: Double = 0.5, unit: String = "%") -> some View {
        VStack {
            LabeledContent(name, value: value.wrappedValue.formatted() + unit)
            Slider(value: value, in: range, step: step).accessibilityLabel(Text(name))
        }
    }
}
