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
    @State private var creditRate: String
    @State private var borrowing: Bool
    @State private var hasMaturity: Bool
    @State private var maturity: Date
    @State private var purchaseLabel: String
    @State private var investmentLabel: String
    @State private var hasDate: Bool
    @State private var busy = false
    @State private var message = ""
    @State private var confirm = false

    init(finance: FinanceModel, row: FinanceRow) {
        self.finance = finance
        _row = State(initialValue: row)
        _purchaseLabel = State(initialValue: row.entry.applePay?.label ?? "")
        _investmentLabel = State(initialValue: row.entry.investmentLabel)
        _hasDate = State(initialValue: row.id.isEmpty || !row.entry.date.isEmpty)
        let loan = row.entry.loan ?? FinanceLoan()
        _terms = State(initialValue: loan)
        _interest = State(initialValue: row.id.isEmpty && row.entry.kind == "Loan" ? "" : financeNumberText(loan.rate))
        _accrued = State(initialValue: loan.accruedDate.isEmpty ? "" : financeNumberText(loan.accrued))
        _accruedDate = State(initialValue: FinancePlan.calendarDay.date(from: loan.accruedDate) ?? Date())
        _repayment = State(initialValue: financeNumberText(loan.repayment))
        _creditRate = State(initialValue: row.entry.creditRate == 0 ? "" : financeNumberText(row.entry.creditRate))
        _borrowing = State(initialValue: row.entry.loan != nil)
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
    private var bank: Bool { row.entry.kind == "Account" }
    private var negative: Bool { (financeNumber(amount) ?? 0) < 0 }
    private var amountLabel: String {
        if rate { return "CHF per unit" }
        if stock { return "Unit price" }
        if loan { return "Outstanding balance" }
        return row.entry.payment ? "Amount" : "Cash balance"
    }

    private var title: String {
        if row.entry.event { return row.id.isEmpty ? "Add event" : "Edit event" }
        let kind = rate ? "exchange rate" : row.entry.payment ? "payment" : row.entry.kind.lowercased()
        return (row.id.isEmpty ? "Add " : "Edit ") + kind
    }

    var body: some View {
        NavigationStack {
            Form {
                if let purchase = row.entry.applePay {
                    Section("Apple Pay") {
                        LabeledContent("Merchant", value: row.entry.name)
                        LabeledContent("Amount", value: row.entry.amount.formatted(.currency(code: row.entry.currency)))
                        LabeledContent("Purchased", value: purchase.date.formatted(date: .abbreviated, time: .shortened))
                        if !purchase.card.isEmpty { LabeledContent("Card", value: purchase.card) }
                        TextField("Label", text: $purchaseLabel)
                        paymentPicker
                        if row.entry.paymentId != nil && row.entry.name != "Apple Pay purchase" {
                            Toggle("Remember this merchant", isOn: Binding(
                                get: { row.entry.applePay?.remember ?? false },
                                set: { row.entry.applePay?.remember = $0 }
                            ))
                        }
                        hint("Choose an expense in the same currency. Remembering the merchant assigns future purchases in that currency.")
                    }
                } else if row.entry.kind == "History" {
                    Section {
                        paymentPicker
                        DatePicker("Date", selection: $start, in: ...Date(), displayedComponents: .date)
                        decimal("Amount (" + row.entry.currency + ")", $amount)
                        TextField("Description (optional)", text: $row.entry.name)
                    }
                } else {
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
                        if bank {
                            LabeledContent("Cash balance") {
                                TextField("Cash balance", text: $amount).keyboardType(.numbersAndPunctuation)
                                    .multilineTextAlignment(.trailing)
                                    .onChange(of: negative) { value in if value { borrowing = true } }
                            }
                        } else {
                            decimal(amountLabel, $amount)
                        }
                        if row.entry.snapshot {
                            if hasDate {
                                DatePicker(stock ? "Price as of" : "Balance as of", selection: $start,
                                           in: ...Date(), displayedComponents: .date)
                            } else {
                                Button(stock ? "Set price date" : "Set balance date") { hasDate = true }
                            }
                        }
                        if row.entry.event {
                            DatePicker("Event date", selection: $start, displayedComponents: .date)
                        } else if row.entry.periodic {
                            Picker("Frequency", selection: $row.entry.frequency) {
                                ForEach(["Weekly", "Monthly", "Quarterly", "Yearly"], id: \.self) { Text($0) }
                            }
                        }
                    }
                }
                if stock || row.entry.payment {
                    Section {
                        Picker("Account (optional)", selection: $row.entry.account) {
                            if row.entry.payment {
                                Text(accounts.count == 1 ? "Automatic · " + accounts[0].entry.name : "Automatic · Shared cash").tag("")
                            } else {
                                Text("None").tag("")
                            }
                            ForEach(accounts) { account in Text(account.entry.name).tag(account.id) }
                        }
                        if row.entry.payment {
                            hint("Automatic uses your only account, or shared cash if you have several. Income reduces borrowing on the selected account first.")
                        }
                    }
                }
                if bank {
                    Section {
                        hint("Enter cash only. A negative balance is already debt. Do not enter it again under Loans.")
                        LabeledContent("Credit interest rate (%)") {
                            TextField("Optional", text: $creditRate).keyboardType(.decimalPad).multilineTextAlignment(.trailing)
                        }
                        hint("Annual interest earned on positive cash.")
                        Toggle("Lombard borrowing", isOn: $borrowing).disabled(negative)
                    }
                }
                if loan || (bank && (negative || borrowing)) { loanFields }
                if rate {
                    Section {
                        Button("Fetch exchange rate") { Task { await lookup() } }.disabled(busy)
                    } footer: {
                        Text("Frankfurter receives the currency pair.")
                    }
                }
                if row.entry.periodic && !row.id.isEmpty {
                    PaymentHistory(finance: finance, row: row, amount: $amount)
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

    private var paymentPicker: some View {
        let purchase = row.entry.applePay != nil
        let choices = finance.report.rows.filter {
            $0.entry.periodic && $0.entry.currency == row.entry.currency && (!purchase || $0.entry.kind == "Expense")
        }
        return Picker(purchase ? "Assign to expense" : "Payment", selection: Binding(
            get: { row.entry.paymentId ?? "" },
            set: { value in
                row.entry.paymentId = value.isEmpty ? nil : value
                if value.isEmpty { row.entry.applePay?.remember = false }
            }
        )) {
            if purchase { Text("Unassigned").tag("") }
            ForEach(choices) { item in Text(item.entry.name).tag(item.id) }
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
        Section("Interest and repayment") {
            if loan {
                Picker("Loan type", selection: $terms.kind) {
                    ForEach(["Lombard", "Mortgage", "Personal"], id: \.self) { Text($0) }
                }
            }
            decimal(bank ? "Debit interest rate (%)" : "Annual rate (%)", $interest)
            if bank { hint("Annual interest charged on negative cash. When posted, it increases the amount owed.") }
            Picker("Interest frequency", selection: $terms.frequency) {
                ForEach(["Monthly", "Quarterly", "Yearly"], id: \.self) { Text($0) }
            }
            if loan {
                Toggle("Add interest to the loan when due", isOn: $terms.capitalise)
                hint("Otherwise, interest is paid from cash.")
            }
            decimal("Monthly principal repayment", $repayment)
            hint(bank ? "Enter 0 if deposits are your only repayments. An extra repayment uses other cash or investments."
                      : "Amount paid towards the borrowed sum each month, excluding interest. Enter 0 for interest-only loans.")
            Toggle("Set maturity", isOn: $hasMaturity)
            if hasMaturity { DatePicker("Maturity", selection: $maturity, displayedComponents: .date) }
        }
        hint("Do not duplicate scheduled repayments under Payments.")
    }

    private func hint(_ text: String) -> some View {
        Text(text).font(.footnote).foregroundStyle(.secondary)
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
        if bank { saved.capitalise = true }
        row.entry.loan = saved
        return true
    }

    private func save() {
        if row.entry.applePay != nil {
            row.entry.applePay?.label = purchaseLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            persist()
            return
        }
        guard let value = financeNumber(amount) else { message = "Enter the amount without thousands separators."; return }
        row.entry.amount = value
        if bank {
            guard let credit = financeNumber(creditRate.isEmpty ? "0" : creditRate) else {
                message = "Check the credit interest rate."
                return
            }
            row.entry.creditRate = credit
            if !borrowing && value >= 0 { row.entry.loan = nil }
        }
        if loan || (bank && (borrowing || value < 0)) {
            if !saveLoan() { return }
        }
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
        if row.entry.event || row.entry.kind == "History" || row.entry.snapshot { row.entry.date = FinancePlan.calendarDay.string(from: start) }
        persist()
    }

    private func persist() {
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
