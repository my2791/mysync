import Charts
import MysyncCore
import SwiftUI

struct FinanceHome: View {
    @ObservedObject var finance: FinanceModel
    let signOut: () -> Void
    @State private var editing: FinanceRow?
    @State private var tab = "Overview"

    private var report: FinanceReport { finance.report }
    private var currency: String { finance.plan.currency }
    private var payments: [FinanceRow] {
        report.rows.filter { $0.entry.payment }.sorted { ($0.next ?? "z") < ($1.next ?? "z") }
    }

    var body: some View {
        TabView(selection: $tab) {
            page("Overview", "square.grid.2x2") { overview }
            page("Accounts", "building.columns") {
                if let totals = report.totals { balance("Total cash", totals.cash) }
                records("Account", "Cash balances")
                records("Rate", "Exchange rates")
                Text("Enter cash separately from investments. Rates are Swiss francs per unit of each currency.")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            page("Investments", "chart.line.uptrend.xyaxis") {
                if let totals = report.totals { balance("Market value", totals.stocks) }
                records("Investment", "Holdings")
                Text("Open a holding to edit or refresh its price.").font(.footnote).foregroundStyle(.secondary)
            }
            page("Payments", "arrow.left.arrow.right") {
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
            }
            page("Simulations", "slider.horizontal.3") {
                if let totals = report.totals { FinanceSimulation(finance: finance, totals: totals) }
            }
        }
        .sheet(item: $editing) { row in FinanceEditor(finance: finance, row: row) }
    }

    private func page<Content: View>(_ title: String, _ icon: String, @ViewBuilder content: () -> Content) -> some View {
        NavigationStack {
            List {
                if let status = finance.status {
                    Button(status) { finance.syncSoon(after: 0) }.font(.footnote)
                }
                ForEach(report.issues, id: \.self) { issue in Text(issue).foregroundStyle(.orange) }
                content()
            }
            .navigationTitle(title)
            .toolbar {
                ToolbarItem(placement: .navigationBarLeading) {
                    NavigationLink {
                        AccountView(account: finance.account, info: finance.info,
                                    warning: signOutWarning(unsent: finance.unsent, kept: "finance records"), signOut: signOut)
                    } label: {
                        Label("Account", systemImage: "person.crop.circle")
                    }
                }
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        add("Account", "Account")
                        add("Investment", "Investment")
                        add("Income", "Income")
                        add("Expense", "Expense")
                        add("Rate", "Exchange rate")
                    } label: {
                        Label("Add", systemImage: "plus")
                    }
                }
            }
        }
        .tabItem { Label(title, systemImage: icon) }.tag(title)
    }

    private func add(_ kind: String, _ title: String) -> some View {
        Button(title) { editing = .draft(kind, currency: currency) }
    }

    @ViewBuilder private var overview: some View {
        if let t = report.totals {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Net worth").foregroundStyle(.secondary)
                    Text(t.cash + t.stocks, format: .currency(code: currency))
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
                balance("Next month’s cash flow", t.income - t.expenses)
            }
            Button { tab = "Simulations" } label: {
                Label("Run a simulation", systemImage: "slider.horizontal.3").font(.headline)
            }
            Section("Upcoming payments") {
                ForEach(payments.filter { $0.next != nil }.prefix(4)) { row in record(row) }
                add("Expense", "Add payment")
            }
        }
        CurrencyPicker(code: $finance.plan.currency, title: "Reporting currency")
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
            ForEach(report.rows.filter { $0.entry.kind == kind }) { row in record(row) }
            add(kind, kind == "Rate" ? "Add exchange rate" : "Add " + kind.lowercased())
        }
    }

    private func record(_ row: FinanceRow) -> some View {
        let e = row.entry
        return Button { editing = row } label: {
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    if row.conflict { Text("Conflict copy").foregroundStyle(.orange) }
                    Text(e.name).font(.headline)
                    if e.payment {
                        Text("\(e.kind) · \(e.frequency) · \(row.next ?? "Past")")
                            .font(.caption).foregroundStyle(.secondary)
                    } else if e.kind == "Investment" {
                        Text("\(e.symbol) · \(e.units.formatted()) units").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer()
                if e.kind == "Rate" {
                    Text("CHF " + String(e.amount))
                } else {
                    Text(e.total, format: .currency(code: e.currency)).monospacedDigit()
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
