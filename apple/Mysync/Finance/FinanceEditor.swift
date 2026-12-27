import Foundation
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
    @State private var key = ""
    @State private var busy = false
    @State private var message = ""
    @State private var confirm = false

    init(finance: FinanceModel, row: FinanceRow) {
        self.finance = finance
        _row = State(initialValue: row)
        _start = State(initialValue: FinancePlan.calendarDay.date(from: row.entry.date) ?? Date())
        _amount = State(initialValue: row.id.isEmpty ? "" : String(row.entry.amount))
        _units = State(initialValue: row.id.isEmpty ? "" : String(row.entry.units))
    }

    private var rate: Bool { row.entry.kind == "Rate" }
    private var stock: Bool { row.entry.kind == "Investment" }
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
                    if !rate { TextField("Name", text: $row.entry.name) }
                    if stock {
                        TextField("Ticker (optional)", text: $row.entry.symbol)
                            .textInputAutocapitalization(.characters).autocorrectionDisabled()
                        TextField("Units", text: $units).keyboardType(.decimalPad)
                    }
                    CurrencyPicker(code: $row.entry.currency, title: "Currency", rate: rate)
                    TextField(rate ? "CHF per unit" : stock ? "Unit price" : "Amount", text: $amount)
                        .keyboardType(.decimalPad)
                    if row.entry.payment {
                        DatePicker("First date", selection: $start, displayedComponents: .date)
                        Picker("Frequency", selection: $row.entry.frequency) {
                            ForEach(["Once", "Weekly", "Monthly", "Quarterly", "Yearly"], id: \.self) { Text($0) }
                        }
                    }
                }
                if rate || stock {
                    Section {
                        if stock { SecureField("Twelve Data API key", text: $key) }
                        Button(rate ? "Fetch exchange rate" : "Fetch price") { Task { await lookup() } }
                            .disabled(busy || (stock && (key.isEmpty || row.entry.symbol.isEmpty)))
                    } footer: {
                        Text(rate ? "Frankfurter receives the currency pair." : "Twelve Data receives the ticker and API key. The key is discarded when this form closes. You can also enter a price manually.")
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
                ToolbarItem(placement: .confirmationAction) { Button("Save") { save() }.disabled(busy) }
            }
        }
    }

    private func number(_ text: String) -> Double? {
        Double(text.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: "."))
    }

    private func save() {
        guard let value = number(amount) else { message = "Check the amount."; return }
        row.entry.amount = value
        if stock {
            guard let count = number(units) else { message = "Check the units."; return }
            row.entry.units = count
            row.entry.symbol = ticker
        }
        if rate { row.entry.name = row.entry.currency }
        if row.entry.payment { row.entry.date = FinancePlan.calendarDay.string(from: start) }
        do { try finance.save(row); dismiss() }
        catch { message = words(error) }
    }

    private var ticker: String { row.entry.symbol.trimmingCharacters(in: .whitespaces).uppercased() }

    private struct Quote: Decodable {
        let currency, symbol, close, datetime, base, quote, date: String?
        let rate: Double?
    }

    @MainActor private func lookup() async {
        let code = row.entry.currency
        let symbol = ticker
        let original = amount
        var parts = URLComponents()
        parts.scheme = "https"
        parts.host = rate ? "api.frankfurter.dev" : "api.twelvedata.com"
        parts.path = rate ? "/v2/rate/\(code)/CHF" : "/quote"
        if stock { parts.queryItems = [URLQueryItem(name: "symbol", value: symbol)] }
        guard let url = parts.url else { return }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 12)
        if stock { request.setValue("apikey " + key, forHTTPHeaderField: "Authorization") }
        busy = true
        message = "Looking up…"
        defer { busy = false }
        let session = URLSession(configuration: .ephemeral)
        defer { session.invalidateAndCancel() }
        do {
            let (data, response) = try await session.data(for: request)
            let result = try JSONDecoder().decode(Quote.self, from: data)
            let matches = rate ? result.base == code && result.quote == "CHF" : result.symbol == symbol && result.currency == code
            guard (response as? HTTPURLResponse)?.statusCode == 200, matches,
                  code == row.entry.currency, symbol == ticker, original == amount,
                  let price = rate ? result.rate : Double(result.close ?? ""), price.isFinite, price > 0
            else { throw URLError(.badServerResponse) }
            amount = String(price)
            message = "Retrieved \(result.date ?? result.datetime ?? ""). Review before saving."
        } catch {
            message = "No matching quote. Check the currency and provider details or enter a value manually."
        }
    }
}
