import Foundation
import MysyncCore
import SwiftUI

struct CurrencyPicker: View {
    @Binding var code: String
    let title: String
    var rate = false

    var body: some View {
        Picker(title, selection: $code) {
            ForEach(Locale.Currency.isoCurrencies.map(\.identifier).filter { !rate || $0 != "CHF" }.sorted(), id: \.self) { currency in
                Text(currency).tag(currency)
            }
        }
    }
}

struct FinanceEditor: View {
    @ObservedObject var finance: FinanceModel
    @Environment(\.dismiss) private var dismiss
    @State private var row: FinanceRow
    @State private var start: Date
    @State private var amount: String
    @State private var units: String
    @State private var terms: FinanceLoan
    @State private var interest: String
    @State private var accrued: String
    @State private var accruedDate: Date
    @State private var repayment: String
    @State private var limit: String
    @State private var maxLtv: String
    @State private var hasMaturity: Bool
    @State private var maturity: Date
    @State private var investmentLabel: String
    @State private var hasDate: Bool
    @State private var busy = false
    @State private var message = ""
    @State private var confirm = false

    init(finance: FinanceModel, row: FinanceRow) {
        self.finance = finance
        _row = State(initialValue: row)
        _investmentLabel = State(initialValue: row.entry.investmentLabel)
        _hasDate = State(initialValue: row.id.isEmpty || !row.entry.date.isEmpty)
        let loan = row.entry.loan ?? FinanceLoan()
        _terms = State(initialValue: loan)
        _interest = State(initialValue: row.id.isEmpty ? "" : financeNumberText(loan.rate))
        _accrued = State(initialValue: loan.accruedDate.isEmpty ? "" : financeNumberText(loan.accrued))
        _accruedDate = State(initialValue: FinancePlan.calendarDay.date(from: loan.accruedDate) ?? Date())
        _repayment = State(initialValue: financeNumberText(loan.repayment))
        _limit = State(initialValue: row.id.isEmpty ? "" : financeNumberText(loan.limit))
        _maxLtv = State(initialValue: financeNumberText(loan.maxLtv))
        _hasMaturity = State(initialValue: !loan.maturity.isEmpty)
        _maturity = State(initialValue: FinancePlan.calendarDay.date(from: loan.maturity) ?? Date())
        _start = State(initialValue: FinancePlan.calendarDay.date(from: row.entry.date) ?? Date())
        _amount = State(initialValue: row.id.isEmpty ? "" : financeNumberText(row.entry.amount))
        _units = State(initialValue: row.id.isEmpty ? "" : financeNumberText(row.entry.units))
    }

    private var loan: Bool { row.entry.kind == "Loan" }
    private var rate: Bool { row.entry.kind == "Rate" }
    private var stock: Bool { row.entry.kind == "Investment" }
    private var accounts: [FinanceRow] { finance.report.rows.filter { $0.entry.kind == "Account" } }
    private var investments: [FinanceRow] { finance.report.rows.filter { $0.entry.kind == "Investment" } }
    private var amountLabel: String {
        if rate { return "CHF per unit" }
        if stock { return "Unit price" }
        if loan { return "Outstanding balance" }
        return row.entry.payment ? "Amount" : "Cash balance"
    }

    private var title: String {
        let kind = rate ? "exchange rate" : row.entry.payment ? "payment" : row.entry.kind.lowercased()
        return (row.id.isEmpty ? "Add " : "Edit ") + kind
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    if row.entry.payment {
                        Picker("Direction", selection: $row.entry.kind) {
                            Text("Expense").tag("Expense")
                            Text("Income").tag("Income")
                        }.pickerStyle(.segmented)
                    }
                    if stock {
                        TextField("Name or ticker", text: $investmentLabel).autocorrectionDisabled()
                        decimal("Units", $units)
                    } else if !rate {
                        TextField("Name", text: $row.entry.name)
                    }
                    CurrencyPicker(code: $row.entry.currency, title: "Currency", rate: rate)
                    decimal(amountLabel, $amount)
                    if row.entry.snapshot {
                        if hasDate {
                            DatePicker(stock ? "Price as of" : "Balance as of", selection: $start,
                                       in: ...Date(), displayedComponents: .date)
                        } else {
                            Button(stock ? "Set price date" : "Set balance date") { hasDate = true }
                        }
                    }
                    if row.entry.payment {
                        DatePicker("First date", selection: $start, displayedComponents: .date)
                        Picker("Frequency", selection: $row.entry.frequency) {
                            ForEach(["Once", "Weekly", "Monthly", "Quarterly", "Yearly"], id: \.self) { Text($0) }
                        }
                    }
                }
                if stock {
                    Section {
                        Picker("Account (optional)", selection: $row.entry.account) {
                            Text("None").tag("")
                            ForEach(accounts) { account in Text(account.entry.name).tag(account.id) }
                        }
                    } footer: {
                        Text("Link this investment to include it when the whole account is pledged.")
                    }
                }
                if row.entry.kind == "Account" {
                    hint("Enter cash only. Exclude investments recorded separately.")
                }
                if loan { loanFields }
                if rate {
                    Section {
                        Button("Fetch exchange rate") { Task { await lookup() } }.disabled(busy)
                    } footer: {
                        Text("Frankfurter receives the currency pair.")
                    }
                }
                if !message.isEmpty { Text(message) }
                if !row.id.isEmpty {
                    Button("Delete", role: .destructive) { confirm = true }
                        .confirmationDialog("Delete this record?", isPresented: $confirm) {
                            Button("Delete", role: .destructive) {
                                do { try finance.remove(row); dismiss() }
                                catch { message = words(error) }
                            }
                        }
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { save() }.disabled(busy || (row.entry.snapshot && !hasDate)) }
            }
        }
    }

    @ViewBuilder private var loanFields: some View {
        Section {
            LabeledContent("Accrued interest") {
                TextField("Optional", text: $accrued).keyboardType(.decimalPad).multilineTextAlignment(.trailing)
            }
            DatePicker("Interest as of", selection: $accruedDate, in: ...Date(), displayedComponents: .date)
                .disabled(accrued.isEmpty)
        } footer: {
            Text("Enter unpaid interest separately. Leave blank if already included in the outstanding balance.")
        }
        Section("Loan terms") {
            Picker("Loan type", selection: $terms.kind) {
                ForEach(["Lombard", "Mortgage", "Personal"], id: \.self) { Text($0) }
            }
            decimal("Annual rate (%)", $interest)
            Toggle("Variable rate", isOn: $terms.variable)
            hint("A variable rate can change. Simulated rate changes apply only to variable loans.")
            Picker("Interest frequency", selection: $terms.frequency) {
                ForEach(["Monthly", "Quarterly", "Yearly"], id: \.self) { Text($0) }
            }
            Toggle("Capitalise interest when due", isOn: $terms.capitalise)
            hint("Add unpaid interest to the loan. Future interest applies to the higher balance. Otherwise, pay from cash.")
            decimal("Monthly principal repayment", $repayment)
            hint("Amount paid towards the borrowed sum each month, excluding interest. Enter 0 for interest-only loans.")
            Toggle("Set maturity", isOn: $hasMaturity)
            if hasMaturity { DatePicker("Maturity", selection: $maturity, displayedComponents: .date) }
        }
        if terms.kind == "Lombard" {
            Section("Credit line") {
                decimal("Credit limit", $limit)
                decimal("Maximum LTV (%)", $maxLtv)
                hint("Loan-to-value is principal divided by pledged assets. Above this percentage, the lender may require repayment or more collateral.")
            }
            if !accounts.isEmpty {
                Section("Whole accounts") {
                    ForEach(accounts) { account in pledge(account) }
                    hint("Includes cash and all linked investments, including future additions.")
                }
            }
            if !investments.isEmpty {
                Section("Investments") {
                    ForEach(investments) { holding in pledge(holding) }
                }
            }
            if accounts.isEmpty && investments.isEmpty {
                Text("Add an account or investment to pledge.")
            } else {
                hint("Select only assets your lender accepts. All count at full value here.")
            }
        }
        hint("Record any cash still held in Accounts. Do not duplicate loan payments under Payments.")
    }

    private func hint(_ text: String) -> some View {
        Text(text).font(.footnote).foregroundStyle(.secondary)
    }

    private func pledge(_ asset: FinanceRow) -> some View {
        let included = terms.collateral.contains(asset.entry.account)
        return Toggle(isOn: Binding(get: {
            included || terms.collateral.contains(asset.id)
        }, set: { selected in
            if selected { terms.collateral.insert(asset.id) }
            else { terms.collateral.remove(asset.id) }
        })) {
            VStack(alignment: .leading) {
                Text(asset.entry.name)
                if asset.entry.kind == "Account" {
                    hint(asset.entry.amount.formatted(.currency(code: asset.entry.currency)) + " cash")
                } else if let account = accounts.first(where: { $0.id == asset.entry.account }) {
                    hint(account.entry.name)
                }
            }
        }.disabled(included)
    }

    private func decimal(_ label: String, _ text: Binding<String>) -> some View {
        LabeledContent(label) {
            TextField(label, text: text).keyboardType(.decimalPad).multilineTextAlignment(.trailing)
        }
    }

    private func saveLoan() -> Bool {
        guard let annual = financeNumber(interest), let principal = financeNumber(repayment) else {
            message = "Enter the rate and repayment without thousands separators."
            return false
        }
        guard let unpaid = financeNumber(accrued.isEmpty ? "0" : accrued), unpaid >= 0 else {
            message = "Enter non-negative accrued interest without thousands separators."
            return false
        }
        var saved = terms
        saved.accrued = unpaid
        saved.accruedDate = accrued.isEmpty ? "" : FinancePlan.calendarDay.string(from: accruedDate)
        saved.rate = annual
        saved.repayment = principal
        saved.maturity = hasMaturity ? FinancePlan.calendarDay.string(from: maturity) : ""
        if terms.kind == "Lombard" {
            guard let credit = financeNumber(limit), let maximum = financeNumber(maxLtv) else {
                message = "Check the credit limit and maximum LTV."
                return false
            }
            saved.limit = credit
            saved.maxLtv = maximum
            let ids = (accounts + investments).map(\.id)
            saved.collateral.formIntersection(ids)
        } else {
            saved.limit = 0
            saved.maxLtv = 0
            saved.collateral = []
        }
        row.entry.loan = saved
        return true
    }

    private func save() {
        guard let value = financeNumber(amount) else { message = "Enter the amount without thousands separators."; return }
        row.entry.amount = value
        if loan && !saveLoan() { return }
        if stock {
            guard let count = financeNumber(units) else { message = "Enter units without thousands separators."; return }
            row.entry.units = count
            // Keep both fields when editing only the price of an older holding.
            if investmentLabel != row.entry.investmentLabel {
                row.entry.name = investmentLabel
                row.entry.symbol = ""
            }
        }
        if rate { row.entry.name = row.entry.currency }
        if row.entry.payment || row.entry.snapshot { row.entry.date = FinancePlan.calendarDay.string(from: start) }
        do { try finance.save(row); dismiss() }
        catch { message = words(error) }
    }

    private struct ExchangeRate: Decodable {
        let base, quote: String
        let date: String?
        let rate: Double
    }

    @MainActor private func lookup() async {
        let code = row.entry.currency
        let original = amount
        var parts = URLComponents()
        parts.scheme = "https"
        parts.host = "api.frankfurter.dev"
        parts.path = "/v2/rate/\(code)/CHF"
        guard let url = parts.url else { return }
        let request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 12)
        busy = true
        message = "Looking up…"
        defer { busy = false }
        let session = URLSession(configuration: .ephemeral)
        defer { session.invalidateAndCancel() }
        do {
            let (data, response) = try await session.data(for: request)
            let result = try JSONDecoder().decode(ExchangeRate.self, from: data)
            guard (response as? HTTPURLResponse)?.statusCode == 200,
                  result.base == code, result.quote == "CHF", code == row.entry.currency, original == amount,
                  result.rate.isFinite, result.rate > 0 else { throw URLError(.badServerResponse) }
            amount = financeNumberText(result.rate)
            message = "Retrieved \(result.date ?? ""). Review before saving."
        } catch {
            message = "No matching rate. Check the currency or enter a value manually."
        }
    }
}
