import XCTest
@testable import MysyncCore

final class FinanceTests: XCTestCase {
    func testExcludingAnAccountLeavesTheBaselineIntact() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let input = #"{"kind":"Account","name":"Savings","currency":"CHF","amount":100}"#
        let id = try replica.saveFinance(id: "", version: 0, input: input, now: 100)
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
        try replica.deleteFinance(id: id, version: 1, now: 200)
    }
}
