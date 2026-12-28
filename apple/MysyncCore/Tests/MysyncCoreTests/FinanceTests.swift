import XCTest
@testable import MysyncCore

final class FinanceTests: XCTestCase {
    func testEditorRequiresUngroupedLocalizedNumbers() {
        let english = Locale(identifier: "en_US")
        let german = Locale(identifier: "de_DE")
        XCTAssertNil(financeNumber("12,500", locale: english))
        XCTAssertNil(financeNumber("1.500", locale: german))
        XCTAssertNil(financeNumber("1.500,75", locale: german))
        XCTAssertEqual(financeNumber("12500.75", locale: english), 12500.75)
        XCTAssertEqual(financeNumber("1500,75", locale: german), 1500.75)
        XCTAssertEqual(financeNumberText(0.0015, locale: german), "0,0015")
        for value in [0.0015, 1.23e-9, 12345.6789123456] {
            XCTAssertEqual(financeNumber(financeNumberText(value, locale: german), locale: german), value)
        }
    }

    func testLombardLoanInSwiftReport() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let fund = #"{"kind":"Investment","name":"VT","currency":"CHF","amount":100,"units":10,"date":"2026-12-30"}"#
        let holding = try replica.saveFinance(id: "", revision: "", input: fund, now: 100)
        let loan = """
        {"kind":"Loan","name":"Portfolio","currency":"CHF","amount":400,"date":"2026-12-31",
         "loan":{"kind":"Lombard","rate":2.5,"variable":true,"frequency":"Monthly","capitalise":false,
         "repayment":0,"maturity":"","limit":800,"maxLtv":50,"collateral":["\(holding)"]}}
        """
        let id = try replica.saveFinance(id: "", revision: "", input: loan, now: 101)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":0,"inflation":0,
         "spending":100,"excluded":[],"funding":"\(id)","shock":30,"shockMonth":1,"capitalise":true}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let totals = try XCTUnwrap(report["totals"] as? [String: Any])
        let rows = try XCTUnwrap(report["rows"] as? [[String: Any]])
        let dates = rows.compactMap { ($0["entry"] as? [String: Any])?["date"] as? String }
        XCTAssertEqual(dates.sorted(), ["2026-12-30", "2026-12-31"])
        XCTAssertEqual(totals["debt"] as? Double, 400)
        XCTAssertEqual(totals["available"] as? Double, 100)
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        let call = try XCTUnwrap(scenario["firstCall"] as? [String: Any])
        XCTAssertEqual(call["month"] as? Int, 1)
        XCTAssertEqual(call["repayment"] as? Double, 50)
        XCTAssertGreaterThan(try XCTUnwrap(scenario["capitalised"] as? Double), 0)
        XCTAssertGreaterThan(try XCTUnwrap(scenario["forcedSales"] as? Double), 100)
    }

    func testPledgedAccountAndAccruedInterest() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let account = #"{"kind":"Account","name":"Broker","currency":"CHF","amount":200}"#
        let bank = try replica.saveFinance(id: "", revision: "", input: account, now: 100)
        let fund = """
        {"kind":"Investment","name":"Fund","currency":"CHF","amount":80,"units":10,"account":"\(bank)"}
        """
        _ = try replica.saveFinance(id: "", revision: "", input: fund, now: 101)
        let loan = """
        {"kind":"Loan","name":"Portfolio","currency":"CHF","amount":400,
         "loan":{"kind":"Lombard","rate":0,"variable":true,"frequency":"Monthly","capitalise":false,
         "accrued":12,"accruedDate":"2026-12-30","repayment":0,"maturity":"","limit":800,
         "maxLtv":50,"collateral":["\(bank)"]}}
        """
        let id = try replica.saveFinance(id: "", revision: "", input: loan, now: 102)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":0,"inflation":0,
         "spending":100,"excluded":[],"funding":"\(id)","capitalise":true}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let totals = try XCTUnwrap(report["totals"] as? [String: Any])
        XCTAssertEqual(totals["debt"] as? Double, 412)
        XCTAssertEqual(totals["available"] as? Double, 100)
        XCTAssertEqual(totals["expenses"] as? Double, 12)
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        XCTAssertEqual(scenario["capitalised"] as? Double, 12)
        XCTAssertEqual((scenario["points"] as? [Double])?.last, 588)
    }

    func testExcludingAnAccountLeavesTheBaselineIntact() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let input = #"{"kind":"Account","name":"Savings","currency":"CHF","amount":100}"#
        let id = try replica.saveFinance(id: "", revision: "", input: input, now: 100)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":5,
         "inflation":2,"spending":100,"excluded":["\(id)"]}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let totals = try XCTUnwrap(report["totals"] as? [String: Any])
        let baseline = try XCTUnwrap(totals["baseline"] as? [String: Any])
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        XCTAssertEqual((baseline["points"] as? [Double])?.last, 100)
        XCTAssertEqual((scenario["points"] as? [Double])?.last, 0)
        let rows = try XCTUnwrap(report["rows"] as? [[String: Any]])
        let revision = try XCTUnwrap(rows.first?["revision"] as? String)
        try replica.deleteFinance(id: id, revision: revision, now: 200)
    }
}
