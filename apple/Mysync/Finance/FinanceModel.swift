import Combine
import Foundation
import MysyncCore

struct FinanceLoan: Codable {
    var kind = "Lombard"
    var rate = 0.0
    var variable = true
    var frequency = "Monthly"
    var capitalise = false
    var accrued = 0.0
    var accruedDate = ""
    var repayment = 0.0
    var maturity = ""
    var limit = 0.0
    var maxLtv = 50.0
    var collateral = Set<String>()
}

struct LoanSecurity: Decodable {
    let collateral, available: Double
    let ltv: Double?
    let call, overLimit: Bool
}

struct MarginCall: Decodable {
    let month: Int
    let name: String
    let ltv: Double?
    let repayment: Double
}

struct FinanceEntry: Codable {
    var kind: String
    var name = ""
    var currency: String
    var amount = 0.0
    var units = 0.0
    var account = ""
    var symbol = "" // Separate ticker on older investments.
    var date = ""
    var frequency = "Once"
    var loan: FinanceLoan?

    enum CodingKeys: String, CodingKey {
        case kind, name, currency, amount, units, symbol, date, account, loan
        case frequency = "repeat"
    }

    var total: Double { kind == "Investment" ? units * amount : amount }
    var payment: Bool { kind == "Expense" || kind == "Income" }
    var snapshot: Bool { kind == "Account" || kind == "Investment" || kind == "Loan" }

    var investmentLabel: String {
        symbol.isEmpty || name.uppercased() == symbol.uppercased() ? name : "\(name) (\(symbol))"
    }
}

struct FinanceRow: Decodable, Identifiable {
    let id: String
    let revision: String
    var entry: FinanceEntry
    let conflict: Bool
    let next: String?
    let value: Double
    var security: LoanSecurity?

    static func draft(_ kind: String, currency: String) -> Self {
        let entry = FinanceEntry(kind: kind, currency: kind == "Rate" ? "USD" : currency)
        return Self(id: "", revision: "", entry: entry, conflict: false, next: nil, value: 0)
    }
}

struct Projection: Decodable {
    let points: [Double]
    let shortfall, limited: Int?
    let firstCall: MarginCall?
    let calls: Int
    let forcedSales, drawn, interest, capitalised, debt, available, service: Double
    let ltv: Double?

    func result(_ currency: String) -> String {
        if let shortfall { return "Shortfall in month \(shortfall)" }
        return (points.last ?? 0).formatted(.currency(code: currency))
    }
}

struct FinanceTotals: Decodable {
    let cash, stocks, income, expenses, debt, available: Double
    let baseline, scenario: Projection
}

struct FinanceReport: Decodable {
    var rows: [FinanceRow] = []
    var issues: [String] = []
    var totals: FinanceTotals?
}

struct FinancePlan: Encodable {
    var currency = "CHF"
    var years = 5
    var growth = 5.0
    var inflation = 2.0
    var spending = 100.0
    var excluded = Set<String>()
    var today = ""
    var funding = ""
    var draw = 0.0
    var capitalise: Bool?
    var shock = 0.0
    var shockMonth = 1
    var rateShift = 0.0

    static var calendarDay: DateFormatter {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_US_POSIX")
        format.calendar = Calendar(identifier: .gregorian)
        format.dateFormat = "yyyy-MM-dd"
        return format
    }
}

@MainActor
final class FinanceModel: SyncedModel {
    override var app: SyncedApp { .finance }

    @Published var plan = FinancePlan(currency: UserDefaults.standard.string(forKey: "currency") ?? "CHF") {
        didSet {
            if plan.currency != oldValue.currency { UserDefaults.standard.set(plan.currency, forKey: "currency") }
            recalculate()
        }
    }
    @Published private(set) var report = FinanceReport()

    override func refresh() {
        super.refresh()
        recalculate()
    }

    private func recalculate() {
        do {
            var input = plan
            input.today = FinancePlan.calendarDay.string(from: Date())
            let json = String(decoding: try JSONEncoder().encode(input), as: UTF8.self)
            let answer = try replica.financeReport(plan: json)
            var loaded = try JSONDecoder().decode(FinanceReport.self, from: Data(answer.utf8))
            loaded.rows.sort { $0.entry.name.localizedStandardCompare($1.entry.name) == .orderedAscending }
            report = loaded
        } catch {
            report = FinanceReport(issues: [words(error)])
        }
    }

    func save(_ row: FinanceRow) throws {
        let input = String(decoding: try JSONEncoder().encode(row.entry), as: UTF8.self)
        _ = try replica.saveFinance(id: row.id, revision: row.revision, input: input, now: now())
        stored()
    }

    func remove(_ row: FinanceRow) throws {
        try replica.deleteFinance(id: row.id, revision: row.revision, now: now())
        stored()
    }
}
