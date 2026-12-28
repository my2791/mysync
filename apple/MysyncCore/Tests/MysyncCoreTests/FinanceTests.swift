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

    func testShortcutPurchaseRetry() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let input = """
        {"kind":"Purchase","name":"Cafe","currency":"EUR","amount":4.5,"date":"2027-01-01","repeat":"Once",
         "applePay":{"at":1798761600000,"label":"Coffee","card":"Everyday","reference":""}}
        """
        XCTAssertFalse(try replica.saveFinance(id: "", revision: "", input: input, now: 100).isEmpty)
        XCTAssertTrue(try replica.saveFinance(id: "", revision: "", input: input, now: 101).isEmpty)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":0,"inflation":0,"spending":100,"excluded":[]}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let rows = try XCTUnwrap(report["rows"] as? [[String: Any]])
        XCTAssertEqual(rows.count, 1)
        let entry = try XCTUnwrap(rows.first?["entry"] as? [String: Any])
        XCTAssertEqual((entry["applePay"] as? [String: Any])?["label"] as? String, "Coffee")
        XCTAssertEqual((report["totals"] as? [String: Any])?["expenses"] as? Double, 0)
    }

    func testHistoryAndSimulationEvent() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let income = #"{"kind":"Income","name":"Pay","currency":"CHF","amount":12000,"repeat":"Yearly"}"#
        let id = try replica.saveFinance(id: "", revision: "", input: income, now: 100)
        let actual = """
        {"kind":"History","name":"","currency":"CHF","amount":10800,"paymentId":"\(id)","date":"2026-03-01"}
        """
        _ = try replica.saveFinance(id: "", revision: "", input: actual, now: 101)
        let event = #"{"kind":"Expense","name":"Trip","currency":"CHF","amount":500,"repeat":"Once","date":"2027-03-01"}"#
        _ = try replica.saveFinance(id: "", revision: "", input: event, now: 102)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":0,"inflation":0,"spending":100,"excluded":[],"basis":"Average"}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let rows = try XCTUnwrap(report["rows"] as? [[String: Any]])
        let history = try XCTUnwrap(rows.first { ($0["id"] as? String) == id }?["history"] as? [String: Any])
        XCTAssertEqual(history["average"] as? Double, 10800)
        XCTAssertEqual(history["monthly"] as? Double, 1000)
        let totals = try XCTUnwrap(report["totals"] as? [String: Any])
        let baseline = try XCTUnwrap(totals["baseline"] as? [String: Any])
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        XCTAssertEqual((baseline["points"] as? [Double])?.last, 12000)
        XCTAssertEqual((scenario["points"] as? [Double])?.last, 10300)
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
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        XCTAssertEqual((scenario["points"] as? [Double])?.first, 600)
        XCTAssertGreaterThan(try XCTUnwrap(scenario["capitalised"] as? Double), 0)
        XCTAssertNil(scenario["firstCall"])
    }

    func testNegativeLiquidityAndAccruedInterest() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let account = """
        {"kind":"Account","name":"Broker","currency":"CHF","amount":-400,"creditRate":0.5,
         "loan":{"kind":"Lombard","rate":0,"frequency":"Monthly","capitalise":true,
         "accrued":12,"accruedDate":"2026-12-30","repayment":0,"maturity":""}}
        """
        let bank = try replica.saveFinance(id: "", revision: "", input: account, now: 100)
        let fund = """
        {"kind":"Investment","name":"Fund","currency":"CHF","amount":100,"units":10,"account":"\(bank)"}
        """
        _ = try replica.saveFinance(id: "", revision: "", input: fund, now: 101)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":0,"inflation":0,
         "spending":100,"excluded":[],"funding":"\(bank)","loanRates":{"\(bank)":3}}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let totals = try XCTUnwrap(report["totals"] as? [String: Any])
        XCTAssertEqual(totals["liquidity"] as? Double, -400)
        XCTAssertEqual(totals["cash"] as? Double, 0)
        XCTAssertEqual(totals["debt"] as? Double, 412)
        XCTAssertEqual(totals["expenses"] as? Double, 0)
        let baseline = try XCTUnwrap(totals["baseline"] as? [String: Any])
        XCTAssertEqual(baseline["capitalised"] as? Double, 12)
        XCTAssertEqual((baseline["points"] as? [Double])?.last, 588)
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        XCTAssertEqual((scenario["points"] as? [Double])?[1], 587)
    }

    func testSalaryCreditsTheSelectedLombardAccount() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let account = """
        {"kind":"Account","name":"Broker","currency":"CHF","amount":-100,"creditRate":12,
         "loan":{"kind":"Lombard","rate":12,"frequency":"Monthly","capitalise":true,"repayment":0,"maturity":""}}
        """
        let bank = try replica.saveFinance(id: "", revision: "", input: account, now: 100)
        let savings = #"{"kind":"Account","name":"Savings","currency":"CHF","amount":500}"#
        _ = try replica.saveFinance(id: "", revision: "", input: savings, now: 101)
        let salary = """
        {"kind":"Income","name":"Pay","currency":"CHF","amount":201,"repeat":"Monthly","account":"\(bank)"}
        """
        let job = try replica.saveFinance(id: "", revision: "", input: salary, now: 102)
        let plan = """
        {"today":"2027-01-01","currency":"CHF","years":1,"growth":0,"inflation":0,"spending":100,"excluded":["\(job)"]}
        """
        let answer = try replica.financeReport(plan: plan)
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(answer.utf8)) as? [String: Any])
        let totals = try XCTUnwrap(report["totals"] as? [String: Any])
        let baseline = try XCTUnwrap(totals["baseline"] as? [String: Any])
        XCTAssertEqual(baseline["debt"] as? Double, 0)
        let balances = try XCTUnwrap(baseline["balances"] as? [String: Double])
        let expected = (0..<11).reduce(100.0) { balance, _ in balance * 1.01 + 201 }
        XCTAssertEqual(try XCTUnwrap(balances[bank]), expected, accuracy: 0.000001)
        let scenario = try XCTUnwrap(totals["scenario"] as? [String: Any])
        XCTAssertGreaterThan(try XCTUnwrap(scenario["debt"] as? Double), 100)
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
