import AppIntents
import Foundation
import MysyncCore

struct LogApplePayPurchase: AppIntent {
    static var title: LocalizedStringResource = "Log Apple Pay Purchase"
    static var description = IntentDescription("Save a purchase from a Wallet transaction automation to MyFinance. Leave the currency blank to use your reporting currency.")
    static var openAppWhenRun: Bool = false

    @Parameter(title: "Amount") var amount: Double
    @Parameter(title: "Merchant") var merchant: String?
    @Parameter(title: "Currency code") var currency: String?
    @Parameter(title: "Card nickname") var card: String?
    @Parameter(title: "Label") var label: String?
    @Parameter(title: "Purchase date") var purchasedAt: Date?
    @Parameter(title: "Unique transaction reference") var reference: String?

    private enum Failure: LocalizedError {
        case signedOut, invalid, storage

        var errorDescription: String? {
            switch self {
            case .signedOut: "Open MyFinance and sign in before logging purchases."
            case .invalid: "Check the purchase amount, currency code, date and text fields."
            case .storage: "Could not confirm the save. Check Payments in MyFinance."
            }
        }
    }

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<String> {
        let app = FinanceApp.shared
        app.cameToFront()
        guard let finance = app.finance else { throw Failure.signedOut }

        func trimmed(_ text: String?) -> String {
            text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        }
        let name = trimmed(merchant)
        let code = trimmed(currency).uppercased()
        let unit = code.isEmpty ? finance.plan.currency : code
        let date = purchasedAt ?? Date()
        guard amount.isFinite, amount > 0, date.timeIntervalSince1970 > 0, date <= Date(),
              Locale.Currency.isoCurrencies.contains(where: { $0.identifier == unit }) else { throw Failure.invalid }

        let purchase = ApplePayPurchase(at: Int64(date.timeIntervalSince1970 * 1000), card: trimmed(card),
                                        label: trimmed(label), reference: trimmed(reference))
        let entry = FinanceEntry(kind: "Purchase", name: name.isEmpty ? "Apple Pay purchase" : name,
                                 currency: unit, amount: amount, date: FinancePlan.calendarDay.string(from: date),
                                 applePay: purchase)
        let input = String(decoding: try JSONEncoder().encode(entry), as: UTF8.self)
        let id: String
        do {
            id = try finance.replica.saveFinance(id: "", revision: "", input: input, now: now())
        } catch {
            throw Failure.invalid
        }
        // A retry can find a previous import in memory after a disk error. Flush it too.
        do {
            try finance.storeOrThrow()
        } catch {
            throw Failure.storage
        }
        finance.refresh()
        finance.syncSoon(after: 0)
        BackgroundSync.schedule()
        return .result(value: id.isEmpty ? "Possible duplicate skipped. Check MyFinance Payments." : "Purchase saved to MyFinance.")
    }
}
