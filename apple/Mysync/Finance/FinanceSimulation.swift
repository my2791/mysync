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

    private var fallback: String {
        finance.report.rows.filter { row in
            guard let history = row.history, !finance.plan.excluded.contains(row.id) else { return false }
            return finance.plan.basis == "Average" ? history.average == nil : history.last12 == nil
        }.map { $0.entry.name }.joined(separator: ", ")
    }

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
            Picker("Payment amounts", selection: $finance.plan.basis) {
                Text("Planned amounts").tag("Planned")
                Text("Historical averages").tag("Average")
                Text("Last 12 months").tag("Last12")
            }
            if finance.plan.basis != "Planned" {
                Text(finance.plan.basis == "Average" ? "Only completed periods with entries count." : "Previous 12 full calendar months. Incomplete coverage uses the plan.")
                    .font(.footnote).foregroundStyle(.secondary)
                if !fallback.isEmpty { Text("Using plan for " + fallback).font(.footnote).foregroundStyle(.secondary) }
            }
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
            ForEach(loans) { row in
                if let loan = row.entry.loan {
                    LabeledContent(row.entry.name + " · simulated annual rate (%)") {
                        TextField(financeNumberText(loan.rate), value: Binding<Double?>(
                            get: { finance.plan.loanRates[row.id] },
                            set: { value in
                                if let value { finance.plan.loanRates[row.id] = min(100, max(0, value)) }
                                else { finance.plan.loanRates[row.id] = nil }
                            }
                        ), format: .number)
                        .keyboardType(.decimalPad).multilineTextAlignment(.trailing)
                    }
                }
            }
            Button("Reset simulation") {
                monthlyDraw = ""
                invalidDraw = false
                finance.plan = FinancePlan(currency: currency)
            }
        }
        Text("Accounts include their own borrowing. Payments on excluded accounts use shared cash unless you also turn off the payment.")
            .font(.footnote).foregroundStyle(.secondary)
        ForEach(["Income", "Expense", "Account", "Investment", "Loan"], id: \.self) { kind in
            let rows = finance.report.rows.filter { $0.entry.kind == kind && !$0.entry.event }
            if !rows.isEmpty {
                Section(kind) {
                    ForEach(rows) { row in
                        Toggle(isOn: included(row.id)) {
                            Text(row.entry.name)
                            let value = (row.history?.simulated ?? row.entry.total).formatted(.currency(code: row.entry.currency))
                            Text(row.entry.payment ? value + " / month" : value)
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        Text("Both plans use the same annual return and inflation. Market drops and rate changes apply only to the simulation. One-time events use their full amount. Recurring expenses rise with inflation. Income pays down the selected account’s borrowing before earning credit interest. Expenses can take it below zero if borrowing is enabled. No taxes, fees or currency changes are modeled.")
            .font(.footnote).foregroundStyle(.secondary)
    }

    @ViewBuilder private var borrowing: some View {
        let choices = loans.filter { $0.entry.loan?.kind == "Lombard" }
        if !choices.isEmpty {
            Section("Fund living costs") {
                Picker("Source", selection: Binding(get: { finance.plan.funding }, set: selectLoan)) {
                    Text("Follow payment accounts").tag("")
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
                    Text("Leave blank or enter 0 to cover cash shortfalls. A fixed draw transfers money to shared cash each month. Payments assigned to an account still go through that account.")
                        .font(.footnote).foregroundStyle(.secondary)
                    Text("This projection assumes the bank allows the requested borrowing.")
                        .font(.footnote).foregroundStyle(.secondary)
                    if row.entry.kind == "Loan" {
                        Toggle("Add interest to debt when due", isOn: Binding(get: {
                            finance.plan.capitalise ?? row.entry.loan?.capitalise ?? false
                        }, set: { finance.plan.capitalise = $0 }))
                    }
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
            metric("Interest added to debt", p.capitalised)
            ForEach(loans) { row in
                if let balance = p.balances[row.id] {
                    metric(row.entry.name + " · balance at end", balance)
                }
            }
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
