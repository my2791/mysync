import Charts
import Foundation
import MysyncCore
import SwiftUI

struct FinanceHome: View {
    @ObservedObject var finance: FinanceModel
    let signOut: () -> Void
    @State private var editing: FinanceRow?
    @Environment(\.horizontalSizeClass) private var width
    @State private var path: [Page] = [.overview]
    @State private var showSettings = false
    @State private var search = ""

    private enum Page: String, CaseIterable, Hashable {
        case overview = "Overview"
        case accounts = "Accounts"
        case investments = "Investments"
        case loans = "Loans"
        case payments = "Payments"
        case simulations = "Simulations"

        var icon: String {
            switch self {
            case .overview: "square.grid.2x2"
            case .accounts: "building.columns"
            case .investments: "chart.line.uptrend.xyaxis"
            case .loans: "creditcard"
            case .payments: "arrow.left.arrow.right"
            case .simulations: "slider.horizontal.3"
            }
        }
    }

    private var sideBySide: Bool { width == .regular }
    private var selection: Page { path.last ?? .overview }

    private var report: FinanceReport { finance.report }
    private var currency: String { finance.plan.currency }
    private var payments: [FinanceRow] {
        report.rows.filter { $0.entry.payment }.sorted { ($0.next ?? "z") < ($1.next ?? "z") }
    }

    private var purchases: [FinanceRow] {
        report.rows.filter { $0.entry.applePay != nil }.sorted { ($0.entry.applePay?.at ?? 0) > ($1.entry.applePay?.at ?? 0) }
    }

    var body: some View {
        Group {
            if sideBySide {
                NavigationSplitView {
                    sidebar.navigationSplitViewColumnWidth(min: 260, ideal: 320, max: 400)
                } detail: {
                    NavigationStack { detail(selection).id(selection) }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $path) {
                    sidebar.navigationDestination(for: Page.self) { page in detail(page) }
                }
            }
        }
        .sheet(item: $editing) { row in FinanceEditor(finance: finance, row: row) }
        .sheet(isPresented: $showSettings) { settings }
    }

    private func count(_ page: Page) -> Int? {
        switch page {
        case .accounts: report.rows.filter { $0.entry.kind == "Account" }.count
        case .investments: report.rows.filter { $0.entry.kind == "Investment" }.count
        case .loans: report.rows.filter { $0.entry.loan != nil }.count
        case .payments: payments.count + purchases.count
        default: nil
        }
    }

    @ViewBuilder private func destination(_ page: Page) -> some View {
        let row = HStack {
            Label(page.rawValue, systemImage: page.icon)
            Spacer()
            if let n = count(page) { Text(String(n)).foregroundStyle(.secondary).monospacedDigit() }
        }
        if sideBySide {
            Button { path = [page] } label: { row.contentShape(Rectangle()) }
                .buttonStyle(.plain)
                .listRowBackground(selection == page ? Color.mysync.opacity(0.14) : nil)
        } else {
            NavigationLink(value: page) { row }
        }
    }

    private var shortcuts: [FinanceRow] {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        return report.rows.filter { row in
            let e = row.entry
            if query.isEmpty { return e.kind == "Account" }
            return [e.name, e.kind, e.currency, e.symbol, e.applePay?.details ?? ""].contains { $0.localizedCaseInsensitiveContains(query) }
        }
    }

    private var sidebar: some View {
        List {
            Section {
                ForEach(Page.allCases, id: \.self) { page in destination(page) }
            }
            Section(search.isEmpty ? "Accounts" : "Search results") {
                ForEach(shortcuts) { row in record(row) }
                if !search.isEmpty && shortcuts.isEmpty { Text("No matching records").foregroundStyle(.secondary) }
                add("Account", "Add account")
            }
        }
        .navigationTitle("Finance")
        .searchable(text: $search, prompt: "Search")
        .toolbar {
            ToolbarItem(placement: .navigationBarLeading) {
                Button { showSettings = true } label: { Label("Settings", systemImage: "gearshape") }
            }
        }
        .safeAreaInset(edge: .bottom) {
            if !sideBySide, let status = finance.status {
                Button(status) { finance.syncSoon(after: 0) }.font(.footnote).padding()
            }
        }
    }

    private var settings: some View {
        NavigationStack {
            Form {
                CurrencyPicker(code: $finance.plan.currency, title: "Reporting currency")
                NavigationLink {
                    AccountView(account: finance.account, info: finance.info,
                                warning: signOutWarning(unsent: finance.unsent, kept: "finance records"), signOut: signOut)
                } label: {
                    Label("Account", systemImage: "person.crop.circle")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { showSettings = false } }
            }
        }
    }

    private func detail(_ page: Page) -> some View {
        List {
            if let status = finance.status {
                Button(status) { finance.syncSoon(after: 0) }.font(.footnote)
            }
            ForEach(report.issues, id: \.self) { issue in Text(issue).foregroundStyle(.orange) }
            switch page {
            case .overview:
                overview
            case .accounts:
                if let totals = report.totals { balance("Net liquidity", totals.liquidity) }
                records("Account", "Cash balances")
                records("Rate", "Exchange rates")
                Text("Enter cash separately from investments. Rates are Swiss francs per unit of each currency.")
                    .font(.footnote).foregroundStyle(.secondary)
            case .investments:
                if let totals = report.totals { balance("Market value", totals.stocks) }
                records("Investment", "Holdings")
                Text("Open a holding to update its unit price and date.").font(.footnote).foregroundStyle(.secondary)
            case .loans:
                records("Loan", "Loans & liabilities")
                if let totals = report.totals {
                    Section("Balance sheet") {
                        debtSummary(totals)
                        balance("Next month’s loan payments", totals.baseline.service)
                    }
                }
                Button("Run a simulation") { path = [.simulations] }
            case .payments:
                if let totals = report.totals {
                    Section("Next month") {
                        balance("Income", totals.income)
                        balance("Expenses", totals.expenses)
                        balance("Net cash flow", totals.income - totals.expenses)
                    }
                }
                Section("Planned payments") { ForEach(payments) { row in record(row) } }
                add("Expense", "Add payment")
                Text("Schedules affect forecasts only. Update balances separately.").font(.footnote).foregroundStyle(.secondary)
                Section("Apple Pay purchases") {
                    DisclosureGroup("Set up iPhone imports") {
                        Text("In Shortcuts on iOS 17 or later, create a Transaction automation for your card. Choose Run Immediately and add Log Apple Pay Purchase.")
                        Text("Use the transaction’s Amount and Merchant. Set a currency code or leave it blank for your reporting currency. Optionally add a card nickname and a label.")
                        Text("Add Show Notification with the action result to see if a possible duplicate was skipped.")
                    }.font(.subheadline)
                    ForEach(purchases) { row in record(row) }
                    Text("Purchase history leaves balances and forecasts unchanged.").font(.footnote).foregroundStyle(.secondary)
                }
            case .simulations:
                if let totals = report.totals { FinanceSimulation(finance: finance, totals: totals) }
            }
        }
        .navigationTitle(page.rawValue)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    add("Account", "Account")
                    add("Investment", "Investment")
                    add("Loan", "Loan")
                    add("Income", "Income")
                    add("Expense", "Expense")
                    add("Rate", "Exchange rate")
                } label: {
                    Label("Add", systemImage: "plus")
                }
            }
        }
    }

    private func add(_ kind: String, _ title: String) -> some View {
        Button(title) { editing = .draft(kind, currency: currency) }
    }

    @ViewBuilder private var overview: some View {
        if let t = report.totals {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Net worth").foregroundStyle(.secondary)
                    Text(t.cash + t.stocks - t.debt, format: .currency(code: currency))
                        .font(.largeTitle.bold()).minimumScaleFactor(0.5).lineLimit(1)
                    ProjectionChart(totals: t, years: finance.plan.years, comparison: false)
                    if let month = t.baseline.shortfall {
                        Text("Shortfall in month \(month)").font(.caption).foregroundStyle(.orange)
                    } else {
                        Text("Projected over \(finance.plan.years) years").font(.caption).foregroundStyle(.secondary)
                    }
                }.padding(.vertical, 8)
                if t.cash + t.stocks > 0 {
                    allocation(t)
                }
                if report.rows.contains(where: { $0.entry.loan != nil }) { debtSummary(t) }
                balance("Next month’s cash flow", t.income - t.expenses)
            }
            Button { path = [.simulations] } label: {
                Label("Run a simulation", systemImage: "slider.horizontal.3").font(.headline)
            }
            Section("Upcoming payments") {
                ForEach(payments.filter { $0.next != nil }.prefix(4)) { row in record(row) }
                add("Expense", "Add payment")
            }
        }
    }

    @ViewBuilder private func debtSummary(_ t: FinanceTotals) -> some View {
        balance("Gross assets", t.cash + t.stocks)
        balance("Outstanding debt", t.debt)
    }

    private func allocation(_ totals: FinanceTotals) -> some View {
        let share = totals.stocks / (totals.cash + totals.stocks)
        return VStack(spacing: 10) {
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Color.mysync.opacity(0.25)
                    Color.mysync.frame(width: proxy.size.width * CGFloat(share))
                }.clipShape(Capsule())
            }.frame(height: 9)
            balance("Investments · " + share.formatted(.percent.precision(.fractionLength(1))), totals.stocks)
            balance("Cash", totals.cash)
        }.padding(.vertical, 6)
    }

    private func balance(_ name: String, _ value: Double) -> some View {
        LabeledContent(name, value: value.formatted(.currency(code: currency)))
    }

    private func records(_ kind: String, _ title: String) -> some View {
        Section(title) {
            ForEach(report.rows.filter { kind == "Loan" ? $0.entry.loan != nil : $0.entry.kind == kind }) { row in record(row, asLoan: kind == "Loan") }
            add(kind, kind == "Rate" ? "Add exchange rate" : "Add " + kind.lowercased())
        }
    }

    private func record(_ row: FinanceRow, asLoan: Bool = false) -> some View {
        let e = row.entry
        return Button { editing = row } label: {
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    if row.conflict { Text("Conflict copy").foregroundStyle(.orange) }
                    Text(e.name).font(.headline)
                    if let purchase = e.applePay {
                        Label(purchase.details, systemImage: "creditcard.fill").font(.caption).foregroundStyle(Color.mysync)
                        Text(purchase.date.formatted(date: .abbreviated, time: .shortened))
                            .font(.caption).foregroundStyle(.secondary)
                    } else if e.payment {
                        Text("\(e.kind) · \(e.frequency) · \(row.next ?? "Past")")
                            .font(.caption).foregroundStyle(.secondary)
                    } else if let loan = e.loan {
                        Text("\(loan.kind) · \(loan.rate.formatted())% · \(loan.frequency)")
                            .font(.caption).foregroundStyle(.secondary)
                    } else if e.kind == "Investment" {
                        let units = "\(financeNumberText(e.units)) × \(e.currency) \(financeNumberText(e.amount))"
                        Text(e.symbol.isEmpty ? units : "\(e.symbol) · \(units)").font(.caption).foregroundStyle(.secondary)
                    }
                    if !e.account.isEmpty {
                        Text(finance.report.rows.first(where: { $0.id == e.account })?.entry.name ?? "Missing account")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    if e.snapshot {
                        if let captured = FinancePlan.calendarDay.date(from: e.date) {
                            Text("As of \(captured.formatted(date: .abbreviated, time: .omitted))")
                                .font(.caption).foregroundStyle(.secondary)
                        } else {
                            Text("Date not recorded").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    if let loan = e.loan, let captured = FinancePlan.calendarDay.date(from: loan.accruedDate) {
                        let amount = loan.accrued.formatted(.currency(code: e.currency))
                        Text("Accrued interest · \(amount) as of \(captured.formatted(date: .abbreviated, time: .omitted))")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer()
                if e.kind == "Rate" {
                    Text("CHF " + String(e.amount))
                } else if e.applePay != nil {
                    Text(-e.amount, format: .currency(code: e.currency)).monospacedDigit()
                } else {
                    Text(asLoan && e.kind == "Account" ? max(0, -e.amount) : e.total, format: .currency(code: e.currency)).monospacedDigit()
                }
            }.contentShape(Rectangle())
        }.buttonStyle(.plain)
    }
}

struct ProjectionChart: View {
    let totals: FinanceTotals
    let years: Int
    let comparison: Bool

    var body: some View {
        Chart {
            ForEach(totals.baseline.points.indices, id: \.self) { i in
                LineMark(x: .value("Month", i), y: .value("Balance", totals.baseline.points[i]),
                         series: .value("Plan", "Current"))
                    .foregroundStyle(comparison ? Color.orange : Color.mysync)
            }
            if comparison {
                ForEach(totals.scenario.points.indices, id: \.self) { i in
                    LineMark(x: .value("Month", i), y: .value("Balance", totals.scenario.points[i]),
                             series: .value("Plan", "Simulation"))
                        .foregroundStyle(Color.mysync)
                }
            }
        }
        .chartXScale(domain: 0...(years * 12))
        .chartXAxisLabel("Months")
        .frame(height: 175)
    }
}
