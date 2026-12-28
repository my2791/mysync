//! Snapshot balances and planned cash flows. A price and its currency, or
//! a payment and its schedule, must survive a conflict as a single unit.
use crate::{Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use time::{Date, Duration, Month};

mod loans;
use loans::{Loan, Portfolio, Terms};

const KIND: &str = "finance";

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    kind: String,
    name: String,
    currency: String,
    amount: f64,
    #[serde(default)]
    units: f64,
    #[serde(default)]
    symbol: String,
    // Investments may belong to a cash account pledged as a whole.
    #[serde(default)]
    account: String,
    // Payment start date or the day a balance or unit price was captured.
    #[serde(default)]
    date: String,
    #[serde(default)]
    repeat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loan: Option<Terms>,
}

fn refused(message: &str) -> Error {
    Error::Refused(message.into())
}

fn date(s: &str) -> Result<Date> {
    let bad = || refused("Use a valid calendar date (YYYY-MM-DD).");
    let [y, m, d]: [&str; 3] = s.split('-').collect::<Vec<_>>().try_into().map_err(|_| bad())?;
    let year = y.parse().map_err(|_| bad())?;
    if !(1900..=9900).contains(&year) {
        return Err(bad());
    }
    Date::from_calendar_date(
        year,
        Month::try_from(m.parse::<u8>().map_err(|_| bad())?).map_err(|_| bad())?,
        d.parse().map_err(|_| bad())?,
    )
    .map_err(|_| bad())
}

// Anchor at the original day so January 31 → February 28 → March 31.
fn shifted(start: Date, months: i32) -> Date {
    let index = start.month() as i32 - 1 + months;
    let year = start.year() + index / 12;
    let month = Month::try_from((index % 12 + 1) as u8).unwrap();
    Date::from_calendar_date(year, month, start.day().min(month.length(year))).unwrap()
}

impl Entry {
    fn validate(&self) -> Result<()> {
        if self.currency.len() != 3 || !self.currency.bytes().all(|c| c.is_ascii_uppercase()) {
            return Err(refused("Use a three-letter currency code."));
        }
        if self.name.trim().is_empty() || self.name.len() > 300 {
            return Err(refused("Enter a short name."));
        }
        if !(0.0..=1e15).contains(&self.amount)
            || (!matches!(self.kind.as_str(), "Account" | "Loan") && self.amount < 1e-15)
        {
            return Err(refused("Enter a positive amount."));
        }
        if self.kind != "Investment" && !self.account.is_empty() {
            return Err(refused("Only investments can link to an account."));
        }
        if self.kind != "Loan" && self.loan.is_some() {
            return Err(refused("Loan terms require a loan record."));
        }
        // Older balances and prices were saved without a capture date.
        if matches!(self.kind.as_str(), "Account" | "Investment" | "Loan") && !self.date.is_empty() {
            date(&self.date)?;
        }
        match self.kind.as_str() {
            "Account" => (),
            "Loan" => self.loan.as_ref().ok_or_else(|| refused("Enter the loan terms."))?.validate()?,
            "Investment" if self.units > 0. && self.units <= 1e12 && self.symbol.len() <= 50 => (),
            "Investment" => return Err(refused("Check the units and ticker.")),
            "Rate" if self.currency != "CHF" => (),
            "Income" | "Expense" => {
                date(&self.date)?;
                if !matches!(self.repeat.as_str(), "Once" | "Weekly" | "Monthly" | "Quarterly" | "Yearly") {
                    return Err(refused("Choose a payment schedule."));
                }
            }
            _ => return Err(refused("Check the entry type and currency.")),
        }
        Ok(())
    }

    fn occurrences(&self, today: Date, until: Date) -> Result<Vec<Date>> {
        let start = date(&self.date)?;
        let mut due = start;
        let mut dates = Vec::new();
        let mut i = 0;
        while due < until {
            if due >= today {
                dates.push(due);
            }
            i += 1;
            due = match self.repeat.as_str() {
                "Weekly" => due + Duration::weeks(1),
                "Monthly" => shifted(start, i),
                "Quarterly" => shifted(start, 3 * i),
                "Yearly" => shifted(start, 12 * i),
                _ => break,
            }
        }
        Ok(dates)
    }
}

#[derive(Deserialize)]
struct Plan {
    today: String,
    currency: String,
    years: i32,
    growth: f64,
    inflation: f64,
    spending: f64,
    excluded: BTreeSet<String>,
    #[serde(default)]
    funding: String,
    #[serde(default)]
    draw: f64,
    capitalise: Option<bool>,
    #[serde(default)]
    shock: f64,
    #[serde(default, rename = "shockMonth")]
    shock_month: usize,
    #[serde(default, rename = "rateShift")]
    rate_shift: f64,
}

#[derive(Default, Clone)]
struct MonthFlow {
    income: f64,
    expense: f64,
    once: f64,
}

// Two devices can independently reach the same version with different edits.
// Keep the original fields opaque to clients so reformatting numbers cannot change the comparison.
fn revision(content: &crate::Content) -> String {
    json!([content.version, content.fields]).to_string()
}

impl Replica {
    // Reject stale forms, including a deletion while the form was open.
    fn check_finance(&self, id: &str, expected: &str) -> Result<()> {
        if self.get(id).is_some_and(|i| i.content.kind == KIND && revision(&i.content) == expected) {
            Ok(())
        } else {
            Err(refused("This record changed. Close and reopen it before trying again."))
        }
    }

    pub fn save_finance(&mut self, id: &str, expected: &str, input: &str, now: i64) -> Result<String> {
        let mut entry: Entry = serde_json::from_str(input).map_err(|_| refused("Check the values."))?;
        entry.validate()?;
        let asset = |key: &str| {
            self.get(key).filter(|i| i.content.kind == KIND).and_then(|mut i| i.content.fields.remove("entry"))
        };
        let pledged = || refused("This asset is already pledged. Remove it from the other loan first.");
        if !entry.account.is_empty() {
            if !asset(&entry.account).is_some_and(|e| e["kind"] == "Account") {
                return Err(refused("Select an existing account."));
            }
            // Moving an individually pledged holding must not give another
            // credit line a claim on that same asset.
            let taken = self.pledges("");
            if taken.contains(id) && taken.contains(entry.account.as_str()) {
                return Err(pledged());
            }
        }
        if let Some(terms) = &mut entry.loan {
            let taken = self.pledges(id);
            let mut covered = Vec::new();
            for key in &terms.collateral {
                let Some(e) = asset(key) else {
                    return Err(refused("Select an existing account or investment."));
                };
                if taken.contains(key.as_str()) {
                    return Err(pledged());
                }
                if e["kind"] == "Account" {
                    if taken.iter().any(|child| asset(child).is_some_and(|v| v["account"] == *key)) {
                        return Err(pledged());
                    }
                } else if e["kind"] == "Investment" {
                    if let Some(parent) = e["account"].as_str().filter(|v| !v.is_empty()) {
                        if taken.contains(parent) {
                            return Err(pledged());
                        }
                        if terms.collateral.contains(parent) {
                            covered.push(key.clone());
                        }
                    }
                } else {
                    return Err(refused("Select an existing account or investment."));
                }
            }
            // Store only the account so its members can change over time.
            for child in covered {
                terms.collateral.remove(&child);
            }
        }
        let fields = [("entry".to_owned(), json!(entry))].into_iter().collect();
        if id.is_empty() {
            self.create(KIND, fields, now)
        } else {
            self.check_finance(id, expected)?;
            self.update(id, fields, now)?;
            Ok(id.into())
        }
    }

    fn pledges(&self, except: &str) -> BTreeSet<&str> {
        self.live_items()
            .filter(|(id, c, _)| *id != except && c.kind == KIND)
            .filter_map(|(_, c, _)| c.fields.get("entry")?["loan"]["collateral"].as_array())
            .flatten()
            .filter_map(|key| key.as_str())
            .collect()
    }

    pub fn delete_finance(&mut self, id: &str, expected: &str, now: i64) -> Result<()> {
        self.check_finance(id, expected)?;
        let taken = self.pledges("");
        let item = self.get(id).unwrap().content;
        if taken.contains(id) || item.fields["entry"]["account"].as_str().is_some_and(|key| taken.contains(key)) {
            return Err(refused("This asset is pledged. Remove it from the loan first."));
        }
        if self
            .live_items()
            .any(|(_, c, _)| c.kind == KIND && c.fields.get("entry").is_some_and(|e| e["account"] == id))
        {
            return Err(refused("Unlink the investments in this account first."));
        }
        self.delete(id, now)
    }

    pub fn finance_report(&self, input: &str) -> Result<String> {
        let plan: Plan = serde_json::from_str(input).map_err(|_| refused("Check the assumptions."))?;
        let today = date(&plan.today)?;
        if !(1..=60).contains(&plan.years)
            || !(-90.0..=50.).contains(&plan.growth)
            || !(0.0..=30.).contains(&plan.inflation)
            || !(0.0..=300.).contains(&plan.spending)
            || !(0.0..=1e15).contains(&plan.draw)
            || !(0.0..=100.).contains(&plan.shock)
            || !(-100.0..=100.).contains(&plan.rate_shift)
        {
            return Err(refused("Check the assumptions."));
        }
        let months = plan.years * 12;
        let dates: Vec<_> = (0..=months).map(|i| shifted(today, i)).collect();
        // A month runs from today to the same day next month, exclusive.
        let mut flows = vec![MonthFlow::default(); months as usize];
        let mut selected = flows.clone();
        let mut baseline = Portfolio::default();
        let mut scenario = Portfolio::default();
        let mut rates = BTreeMap::from([("CHF".to_string(), 1.)]);
        let mut entries = vec![];
        let mut issues = BTreeSet::new();
        for (id, content, _) in self.live_items().filter(|(_, c, _)| c.kind == KIND) {
            let entry: Entry = serde_json::from_value(content.fields.get("entry").cloned().unwrap_or_default())
                .map_err(|_| refused("Unknown finance record."))?;
            entry.validate()?;
            let conflict = content.conflict_of.as_ref().is_some_and(|original| self.get(original).is_some());
            if conflict {
                issues.insert("Resolve conflict copies before using totals.".to_string());
            }
            if entry.kind == "Rate" && rates.insert(entry.currency.clone(), entry.amount).is_some() {
                issues.insert(format!("Remove duplicate {} rates.", entry.currency));
            }
            entries.push((id, revision(content), conflict, entry));
        }
        let accounts: BTreeSet<_> =
            entries.iter().filter(|(_, _, _, e)| e.kind == "Account").map(|(id, ..)| *id).collect();
        let mut members = BTreeMap::<String, Vec<String>>::new();
        for (id, _, _, e) in &entries {
            if !e.account.is_empty() {
                if !accounts.contains(e.account.as_str()) {
                    issues.insert(format!("Check the missing account for {}.", e.name));
                }
                members.entry(e.account.clone()).or_default().push(id.to_string());
            }
        }
        let mut rows = vec![];
        let mut stocks = 0.;
        for (id, revision, conflict, e) in entries {
            let included = !plan.excluded.contains(id);
            let mut next = None;
            let mut fx = 1.;
            if e.kind != "Rate" && e.currency != plan.currency {
                for code in [&e.currency, &plan.currency] {
                    if !rates.contains_key(code) {
                        issues.insert(format!("Add a {code} exchange rate."));
                    }
                }
                fx = rates.get(&e.currency).unwrap_or(&1.) / rates.get(&plan.currency).unwrap_or(&1.);
            }
            let mut value = e.amount * fx;
            match e.kind.as_str() {
                "Rate" => (),
                "Account" => {
                    baseline.accounts.insert(id.to_owned(), value);
                    if included {
                        scenario.accounts.insert(id.to_owned(), value);
                    }
                }
                "Investment" => {
                    value *= e.units;
                    stocks += value;
                    baseline.investments.insert(id.to_owned(), value);
                    if included {
                        scenario.investments.insert(id.to_owned(), value);
                    }
                }
                "Loan" => {
                    // Expand at report time so new holdings follow the account.
                    // Excluding an account in a scenario excludes just its cash.
                    let terms = e.loan.as_ref().expect("validated");
                    let mut expanded = terms.clone();
                    for key in &terms.collateral {
                        if let Some(children) = members.get(key) {
                            expanded.collateral.extend(children.iter().cloned());
                        }
                    }
                    let loan = Loan::new(id, &e.name, &expanded, value, fx)?;
                    if included {
                        scenario.loans.push(loan.clone());
                    }
                    baseline.loans.push(loan);
                }
                _ => {
                    let until = dates[months as usize];
                    let due = e.occurrences(today, until)?;
                    next = due.first().copied().or_else(|| date(&e.date).ok().filter(|d| *d >= until));
                    for d in due {
                        let i = dates.partition_point(|v| *v <= d) - 1;
                        let apply = |f: &mut MonthFlow| match e.kind.as_str() {
                            "Income" => f.income += value,
                            _ if e.repeat == "Once" => f.once += value,
                            _ => f.expense += value,
                        };
                        apply(&mut flows[i]);
                        if included {
                            apply(&mut selected[i]);
                        }
                    }
                }
            }
            rows.push(json!({"id": id, "revision": revision, "conflict": conflict,
                "entry":e,"next":next.map(|d|d.to_string()),"value":value}));
        }
        let cash: f64 = baseline.accounts.values().sum();
        baseline.allocate(&mut issues, false);
        scenario.allocate(&mut issues, true);
        for row in &mut rows {
            if row["entry"]["kind"] == "Loan" {
                row["security"] = json!(baseline.snapshot(row["id"].as_str().unwrap(), today));
            }
        }
        let f = &flows[0];
        let totals = issues.is_empty().then(|| {
            let debt = baseline.debt();
            let available = baseline.available(today);
            let current = baseline.project(&plan, &dates, &flows, false);
            json!({"cash":cash,"stocks":stocks,"debt":debt,"available":available,
                "income":f.income,"expenses":f.expense+f.once+current.service,
                "baseline":current,"scenario":scenario.project(&plan, &dates, &selected, true)})
        });
        Ok(json!({"rows":rows,"issues":issues,"totals":totals}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    fn report(r: &Replica, excluded: Vec<String>) -> Value {
        let plan = json!({"today":"2028-01-31","years":1,"currency":"CHF","growth":0,"inflation":0,"spending":100,"excluded":excluded});
        serde_json::from_str(&r.finance_report(&plan.to_string()).unwrap()).unwrap()
    }
    fn add(r: &mut Replica, e: Value) -> String {
        r.save_finance("", "", &e.to_string(), 123).unwrap()
    }

    fn secured(holding: &str, amount: f64) -> Value {
        json!({"kind":"Loan","name":"Credit","amount":amount,"currency":"CHF",
            "loan":{"kind":"Lombard","rate":0,"variable":true,"frequency":"Monthly","capitalise":false,
            "repayment":0,"maturity":"","limit":1000,"maxLtv":50,"collateral":[holding]}})
    }

    fn simulate(r: &Replica, changes: Value) -> Value {
        let mut plan = json!({"today":"2028-01-31","years":1,"currency":"CHF","growth":0,"inflation":0,"spending":100,"excluded":[]});
        plan.as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        serde_json::from_str::<Value>(&r.finance_report(&plan.to_string()).unwrap()).unwrap()["totals"].take()
    }

    #[test]
    fn snapshot_dates_are_metadata_and_survive_sync() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Cash","amount":200,"currency":"CHF"}));
        let fund = add(
            &mut r,
            json!({"kind":"Investment","name":"Fund","symbol":"VT","amount":100,"units":10,"currency":"CHF"}),
        );
        let line = add(&mut r, secured(&fund, 100.));
        let before = report(&r, vec![]);
        for id in [&bank, &fund, &line] {
            let item = r.get(id).unwrap().content;
            let mut entry = item.fields["entry"].clone();
            let rev = revision(&item);
            entry["date"] = json!("2027-02-29");
            assert!(r.save_finance(id, &rev, &entry.to_string(), 456).is_err());
            entry["date"] = json!("2027-02-28");
            r.save_finance(id, &rev, &entry.to_string(), 456).unwrap();
            assert!(r.save_finance(id, &rev, &entry.to_string(), 789).is_err());
        }
        let mut server = crate::replica::testing::MemoryServer::default();
        let mut other = Replica::new([1; 32]);
        for device in [&mut r, &mut other] {
            let response = server.sync(&device.begin_sync().unwrap());
            device.finish_sync(&response).unwrap();
        }
        let after = report(&other, vec![]);
        assert_eq!(before["totals"], after["totals"]);
        assert_eq!(after["rows"].as_array().unwrap().len(), 3);
        for row in after["rows"].as_array().unwrap() {
            assert_eq!(row["entry"]["date"], "2027-02-28");
            assert!(row["next"].is_null());
        }
    }

    #[test]
    fn account_pledge_follows_investments_and_only_securities_move_with_the_market() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Broker","amount":200,"currency":"CHF"}));
        let loan = add(&mut r, secured(&bank, 400.));
        let fund = add(
            &mut r,
            json!({"kind":"Investment","name":"ETF","amount":100,"units":10,"currency":"USD","account":bank}),
        );
        add(&mut r, json!({"kind":"Rate","name":"USD","currency":"USD","amount":0.8}));
        let t = simulate(&r, json!({"funding":loan,"shock":50}));
        assert_eq!(t["cash"], 200.);
        assert_eq!(t["stocks"], 800.);
        assert_eq!(t["available"], 100.);
        assert_eq!(t["baseline"]["points"][12], 600.);
        let s = &t["scenario"];
        assert_eq!(s["firstCall"]["repayment"], 100.);
        assert_eq!(s["forcedSales"], 0.);
        assert_eq!(s["debt"], 200.);
        assert_eq!(s["points"][12], 200.);
        assert_eq!(s["ltv"], 50.);
        let without_cash = simulate(&r, json!({"excluded":[bank]}));
        assert_eq!(without_cash["scenario"]["points"][0], 400.);
        assert_eq!(without_cash["scenario"]["calls"], 0);
        let without_fund = simulate(&r, json!({"excluded":[fund]}));
        assert_eq!(without_fund["scenario"]["shortfall"], 1);
        let without_loan = simulate(&r, json!({"excluded":[loan]}));
        assert_eq!(without_loan["scenario"]["points"][0], 1000.);
        assert!(r.save_finance("", "", &secured(&fund, 0.).to_string(), 0).is_err());
        for key in [&bank, &fund] {
            assert!(r.delete_finance(key, &revision(&r.get(key).unwrap().content), 0).is_err());
        }
    }

    #[test]
    fn spending_pledged_cash_reduces_capacity_and_cannot_create_money() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Broker","amount":500,"currency":"CHF"}));
        let loan = add(&mut r, secured(&bank, 100.));
        add(
            &mut r,
            json!({"kind":"Expense","name":"Bill","repeat":"Once","date":"2028-01-31","amount":100,"currency":"CHF"}),
        );
        let t = simulate(&r, json!({"funding":loan,"growth":10,"shock":100}));
        let s = &t["scenario"];
        assert_eq!(s["drawn"], 0.);
        assert_eq!(s["available"], 100.);
        assert_eq!(s["points"][12], 300.);
        assert_eq!(s["ltv"], 25.);
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","date":"2028-01-31","amount":100,"currency":"CHF","repeat":"Monthly"}),
        );
        let t = simulate(&r, json!({}));
        assert_eq!(t["scenario"]["shortfall"], 4);
        assert_eq!(t["scenario"]["forcedSales"], 0.);
    }

    #[test]
    fn linked_assets_cannot_be_pledged_twice_in_either_order() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Broker","amount":0,"currency":"CHF"}));
        let mut entry =
            json!({"kind":"Investment","name":"Fund","amount":100,"units":1,"currency":"CHF","account":bank});
        let fund = add(&mut r, entry.clone());
        let direct = add(&mut r, secured(&fund, 0.));
        assert!(r.save_finance("", "", &secured(&bank, 0.).to_string(), 0).is_err());
        assert!(r.delete_finance(&bank, &revision(&r.get(&bank).unwrap().content), 0).is_err());
        let second = add(&mut r, json!({"kind":"Account","name":"Other","amount":100,"currency":"CHF"}));
        add(&mut r, secured(&second, 0.));
        entry["account"] = json!(second);
        assert!(r.save_finance(&fund, &revision(&r.get(&fund).unwrap().content), &entry.to_string(), 0).is_err());
        let mut whole = secured(&bank, 0.);
        whole["loan"]["collateral"] = json!([bank, fund]);
        r.save_finance(&direct, &revision(&r.get(&direct).unwrap().content), &whole.to_string(), 0).unwrap();
        assert_eq!(simulate(&r, json!({}))["available"], 100.);
    }

    #[test]
    fn opening_interest_is_owed_once_and_compounds_only_after_posting() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Cash","amount":1000,"currency":"CHF"}));
        add(&mut r, json!({"kind":"Rate","name":"USD","currency":"USD","amount":0.8}));
        let mut loan = secured(&bank, 125.);
        loan["currency"] = json!("USD");
        loan["loan"]["rate"] = json!(12);
        loan["loan"]["frequency"] = json!("Quarterly");
        loan["loan"]["accrued"] = json!(10);
        assert!(r.save_finance("", "", &loan.to_string(), 0).is_err());
        loan["loan"]["accruedDate"] = json!("2027-02-29");
        assert!(r.save_finance("", "", &loan.to_string(), 0).is_err());
        loan["loan"]["accruedDate"] = json!("2028-01-30");
        loan["loan"]["accrued"] = json!(-10);
        assert!(r.save_finance("", "", &loan.to_string(), 0).is_err());
        loan["loan"]["accrued"] = json!(10);
        let id = add(&mut r, loan);
        let t = simulate(&r, json!({"funding":id,"capitalise":true}));
        assert_eq!(t["debt"], 108.);
        assert_eq!(t["available"], 400.);
        assert_eq!(t["baseline"]["debt"], 100.);
        assert_eq!(t["baseline"]["interest"], 12.);
        assert_eq!(t["baseline"]["points"][12], 880.);
        let s = &t["scenario"];
        assert_eq!(s["points"][0], 892.);
        assert_eq!(s["points"][3], 889.);
        assert_eq!(s["points"][4], 887.89);
        assert!((s["debt"].as_f64().unwrap() - 111. * 1.03_f64.powi(3)).abs() < 1e-8);
        assert_eq!(simulate(&r, json!({"excluded":[id]}))["scenario"]["points"][0], 1000.);
    }

    #[test]
    fn two_lines_use_spare_collateral_regardless_of_ids() {
        for reverse in [false, true] {
            let mut r = Replica::new([1; 32]);
            // Start with two identical lines, then draw against the smaller holding
            // on either the lower or higher loan ID.
            let mut lines = [(); 2].map(|_| {
                let holding =
                    add(&mut r, json!({"kind":"Investment","name":"Fund","amount":500000,"units":1,"currency":"CHF"}));
                (add(&mut r, secured(&holding, 0.)), holding)
            });
            lines.sort();
            let (id, holding) = &lines[usize::from(reverse)];
            let mut loan = secured(holding, 4000.);
            loan["loan"]["limit"] = json!(10000);
            let small = json!({"kind":"Investment","name":"Fund","amount":10000,"units":1,"currency":"CHF"});
            for (key, entry) in [(holding, small), (id, loan)] {
                let rev = revision(&r.get(key).unwrap().content);
                r.save_finance(key, &rev, &entry.to_string(), 124).unwrap();
            }
            let costs = add(
                &mut r,
                json!({"kind":"Expense","name":"Rent","amount":2500,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
            );
            let t = simulate(&r, json!({"excluded":[costs],"shock":70,"shockMonth":3}));
            let base = &t["baseline"];
            let shock = &t["scenario"];
            assert!(base["shortfall"].is_null());
            assert_eq!(base["calls"], 0);
            assert!((base["points"][12].as_f64().unwrap() - 476000.).abs() < 1e-6);
            assert!(shock["shortfall"].is_null());
            assert_eq!(shock["firstCall"]["month"], 3);
            assert_eq!(shock["firstCall"]["repayment"], 2500.);
            assert_eq!(shock["forcedSales"], 2500.);
            assert!((shock["points"][12].as_f64().unwrap() - 149000.).abs() < 1e-6);
        }
    }

    #[test]
    fn lines_at_their_limits_can_release_equity_but_not_more() {
        let mut r = Replica::new([1; 32]);
        for amount in [100., 500.] {
            let fund =
                add(&mut r, json!({"kind":"Investment","name":"Fund","currency":"CHF","amount":amount,"units":1}));
            add(&mut r, secured(&fund, amount / 2.));
        }
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","amount":150,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
        );
        let t = simulate(&r, json!({}));
        let s = &t["baseline"];
        assert_eq!(s["points"], json!([300., 150., 0.]));
        assert_eq!(s["shortfall"], 3);
        assert_eq!(s["forcedSales"], 300.);
    }

    #[test]
    fn margin_roundoff_does_not_change_viability_across_reporting_currencies() {
        let mut r = Replica::new([1; 32]);
        let fund = add(
            &mut r,
            json!({"kind":"Investment","name":"Fund","currency":"VND","units":1,"amount":50_000_000_000_u64}),
        );
        let mut loan = secured(&fund, 0.);
        loan["currency"] = json!("VND");
        loan["loan"]["rate"] = json!(6);
        loan["loan"]["capitalise"] = json!(true);
        loan["loan"]["limit"] = json!(50_000_000_000_u64);
        let id = add(&mut r, loan);
        add(&mut r, json!({"kind":"Rate","name":"VND","currency":"VND","amount":0.00003}));
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","currency":"VND","amount":600_000_000,"date":"2028-01-31","repeat":"Monthly"}),
        );
        let run = |currency: &str| {
            simulate(&r, json!({"years":5,"growth":3,"funding":id,"currency":currency}))["scenario"].take()
        };
        let vnd = run("VND");
        let chf = run("CHF");
        assert!(vnd["shortfall"].is_null());
        assert!(chf["shortfall"].is_null());
        assert_eq!(vnd["calls"], chf["calls"]);
        assert!((vnd["points"][60].as_f64().unwrap() * 0.00003 - chf["points"][60].as_f64().unwrap()).abs() < 1e-6);
    }

    #[test]
    fn opening_call_does_not_hide_unrelated_debt_service() {
        let mut r = Replica::new([1; 32]);
        let fund = add(&mut r, json!({"kind":"Investment","name":"Fund","currency":"CHF","units":1,"amount":100}));
        add(&mut r, secured(&fund, 150.));
        add(
            &mut r,
            json!({"kind":"Loan","name":"Home","currency":"CHF","amount":5000,
            "loan":{"kind":"Mortgage","rate":0,"variable":false,"frequency":"Monthly","capitalise":false,
            "repayment":245,"maturity":"","limit":0,"maxLtv":0,"collateral":[]}}),
        );
        let t = simulate(&r, json!({}));
        assert_eq!(t["baseline"]["shortfall"], 1);
        assert_eq!(t["expenses"], 245.);
        assert_eq!(t["baseline"]["service"], 245.);
    }

    #[test]
    fn draws_cover_living_costs_without_creating_wealth() {
        let mut r = Replica::new([1; 32]);
        let fund = add(&mut r, json!({"kind":"Investment","name":"Fund","amount":100,"units":100,"currency":"CHF"}));
        let id = add(&mut r, secured(&fund, 0.));
        let pay = add(
            &mut r,
            json!({"kind":"Income","name":"Pay","amount":75,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
        );
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","amount":75,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
        );
        let t = simulate(&r, json!({"funding":id,"excluded":[pay],"rateShift":12,"capitalise":true}));
        assert_eq!(t["baseline"]["points"][12], 10000.);
        let s = &t["scenario"];
        assert_eq!(s["drawn"], 900.);
        let balance = (0..12).fold(0., |balance, _| (balance + 75.) * 1.01);
        assert!((s["debt"].as_f64().unwrap() - balance).abs() < 1e-6);
        assert!((s["points"][12].as_f64().unwrap() - (10000. - balance)).abs() < 1e-6);
        assert_eq!(s["capitalised"], s["interest"]);
        let paid = simulate(&r, json!({"funding":id,"excluded":[pay],"rateShift":12}));
        assert_eq!(paid["scenario"]["debt"], 900.);
        assert_eq!(paid["scenario"]["interest"], 58.5);
        let fixed = simulate(&r, json!({"funding":id,"draw":200}));
        assert_eq!(fixed["scenario"]["drawn"], 1000.);
        assert_eq!(fixed["scenario"]["limited"], 6);
        assert_eq!(fixed["scenario"]["points"][12], 10000.);
        assert_eq!(report(&r, vec![])["totals"]["debt"], 0.);
    }

    #[test]
    fn crash_forces_sale_and_excluded_collateral_can_leave_a_shortfall() {
        let mut r = Replica::new([1; 32]);
        let fund = add(&mut r, json!({"kind":"Investment","name":"Fund","amount":100,"units":10,"currency":"CHF"}));
        let id = add(&mut r, secured(&fund, 400.));
        let t = simulate(&r, json!({"shock":30,"funding":id}));
        assert_eq!(t["available"], 100.);
        assert_eq!(t["baseline"]["points"][12], 600.);
        let s = &t["scenario"];
        assert_eq!(s["firstCall"]["month"], 1);
        assert_eq!(s["firstCall"]["repayment"], 50.);
        assert_eq!(s["calls"], 1);
        assert_eq!(s["forcedSales"], 100.);
        assert_eq!(s["debt"], 300.);
        assert_eq!(s["ltv"], 50.);
        assert_eq!(s["points"][12], 300.);
        let no_fund = simulate(&r, json!({"excluded":[fund]}));
        assert_eq!(no_fund["scenario"]["shortfall"], 1);
        assert_eq!(no_fund["scenario"]["points"][0], -400.);
        let no_loan = simulate(&r, json!({"excluded":[id],"funding":id,"draw":20}));
        assert_eq!(no_loan["scenario"]["points"][12], 1000.);
        assert_eq!(no_loan["scenario"]["drawn"], 0.);
        add(&mut r, json!({"kind":"Account","name":"Savings","currency":"CHF","amount":50}));
        let cash = simulate(&r, json!({"shock":30}));
        assert_eq!(cash["scenario"]["forcedSales"], 0.);
        assert_eq!(cash["scenario"]["debt"], 350.);
    }

    #[test]
    fn later_shock_hits_drawn_balance_and_capitalised_interest_can_trigger_a_call() {
        let mut r = Replica::new([1; 32]);
        let fund = add(&mut r, json!({"kind":"Investment","name":"Fund","amount":100,"units":10,"currency":"CHF"}));
        let id = add(&mut r, secured(&fund, 0.));
        let t = simulate(&r, json!({"shock":30,"shockMonth":5,"funding":id,"draw":100}));
        let s = &t["scenario"];
        assert_eq!(s["firstCall"]["month"], 5);
        assert_eq!(s["firstCall"]["repayment"], 50.);
        assert_eq!(s["points"][4], 1000.);
        assert_eq!(s["points"][5], 700.);
        let t = simulate(&r, json!({"funding":id,"draw":500,"rateShift":12,"capitalise":true}));
        let s = &t["scenario"];
        assert_eq!(s["firstCall"]["month"], 1);
        assert_eq!(s["firstCall"]["repayment"], 5.);
        assert_eq!(s["points"][1], 995.);
    }

    #[test]
    fn secured_borrowing_converts_currency_and_prevents_double_pledges() {
        let mut r = Replica::new([1; 32]);
        let fund = add(&mut r, json!({"kind":"Investment","name":"Fund","amount":100,"units":100,"currency":"CHF"}));
        let mut loan = secured(&fund, 100.);
        loan["currency"] = json!("USD");
        let id = add(&mut r, loan.clone());
        assert!(report(&r, vec![])["totals"].is_null());
        add(&mut r, json!({"kind":"Rate","name":"USD","currency":"USD","amount":0.8}));
        let t = simulate(&r, json!({"funding":id,"draw":10}));
        assert_eq!(t["debt"], 80.);
        assert_eq!(t["available"], 720.);
        assert_eq!(t["scenario"]["drawn"], 96.);
        assert_eq!(t["scenario"]["debt"], 176.);
        assert!(r.save_finance("", "", &loan.to_string(), 0).is_err());
        assert!(r.delete_finance(&fund, &revision(&r.get(&fund).unwrap().content), 0).is_err());
        assert!(r.save_finance("", "", &secured("missing", 0.).to_string(), 0).is_err());
    }

    #[test]
    fn repayments_and_maturity_are_transfers_and_interest_accrues_between_postings() {
        let mut r = Replica::new([1; 32]);
        add(&mut r, json!({"kind":"Account","name":"Cash","currency":"CHF","amount":1000}));
        add(
            &mut r,
            json!({"kind":"Loan","name":"Home","currency":"CHF","amount":500,
            "loan":{"kind":"Mortgage","rate":12,"variable":false,"frequency":"Quarterly","capitalise":true,
            "repayment":100,"maturity":"2028-05-01","limit":0,"maxLtv":0,"collateral":[]}}),
        );
        let t = simulate(&r, json!({"rateShift":10}));
        assert_eq!(t["expenses"], 100.);
        let s = &t["scenario"];
        assert_eq!(s["points"][1], 495.);
        assert_eq!(s["points"][3], 488.);
        assert_eq!(s["capitalised"], 12.);
        assert_eq!(s["debt"], 0.);
        assert!((s["points"][12].as_f64().unwrap() - 485.88).abs() < 1e-6);
    }

    #[test]
    fn independent_switches_and_foreign_assets() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Cash","currency":"CHF","amount":400}));
        add(&mut r, json!({"kind":"Investment","name":"Stock","currency":"USD","amount":100,"units":10}));
        assert!(report(&r, vec![])["totals"].is_null());
        add(&mut r, json!({"kind":"Rate","name":"USD","currency":"USD","amount":0.8}));
        let job = add(
            &mut r,
            json!({"kind":"Income","name":"Pay","currency":"CHF","amount":200,"date":"2027-01-31","repeat":"Monthly"}),
        );
        add(
            &mut r,
            json!({"kind":"Income","name":"Other","currency":"CHF","amount":50,"date":"2027-01-31","repeat":"Monthly"}),
        );
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","currency":"CHF","amount":250,"date":"2028-01-31","repeat":"Monthly"}),
        );
        let once = add(
            &mut r,
            json!({"kind":"Expense","name":"Fee","currency":"CHF","amount":20,"date":"2028-02-29","repeat":"Once"}),
        );
        let t = &report(&r, vec![bank, job, once])["totals"];
        assert_eq!(t["baseline"]["points"][1], 1200.);
        assert_eq!(t["baseline"]["points"][12], 1180.);
        assert_eq!(t["scenario"]["points"][0], 800.);
        assert_eq!(t["scenario"]["shortfall"], 5);
        assert_eq!(report(&r, vec![])["totals"]["scenario"], t["baseline"]);
    }

    #[test]
    fn investments_compound_and_cash_does_not() {
        let mut r = Replica::new([2; 32]);
        add(&mut r, json!({"kind":"Account","name":"Cash","currency":"CHF","amount":1000}));
        add(&mut r, json!({"kind":"Investment","name":"Fund","currency":"CHF","units":10,"amount":100}));
        let plan = json!({"today":"2028-01-31","years":1,"currency":"CHF","growth":10,"inflation":0,"spending":100,"excluded":[]});
        let data: Value = serde_json::from_str(&r.finance_report(&plan.to_string()).unwrap()).unwrap();
        let end = data["totals"]["scenario"]["points"][12].as_f64().unwrap();
        assert!((end - 2100.).abs() < 1e-6);
    }

    #[test]
    fn weekly_and_quarterly_schedules_stop_at_the_horizon() {
        let mut e:Entry=serde_json::from_value(json!({"kind":"Expense","name":"Bill","currency":"CHF","amount":100,"date":"2027-12-31","repeat":"Quarterly"})).unwrap();
        let upcoming = |e: &Entry| e.occurrences(date("2028-01-01").unwrap(), date("2028-12-31").unwrap()).unwrap();
        assert_eq!(upcoming(&e).len(), 3);
        e.repeat = "Weekly".into();
        assert_eq!(upcoming(&e).len(), 52);
        e.repeat = "Once".into();
        assert!(upcoming(&e).is_empty());
    }

    #[test]
    fn stale_form_after_equal_version_conflict() {
        let mut server = crate::replica::testing::MemoryServer::default();
        let mut sync = |r: &mut Replica| {
            let response = server.sync(&r.begin_sync().unwrap());
            r.finish_sync(&response).unwrap()
        };
        let (mut a, mut b) = (Replica::new([3; 32]), Replica::new([3; 32]));
        let savings = |amount: i32| json!({"kind":"Account","name":"Savings","currency":"CHF","amount":amount});
        let id = add(&mut a, savings(100));
        sync(&mut a);
        sync(&mut b);
        let opened_revision = |r: &Replica| report(r, vec![])["rows"][0]["revision"].as_str().unwrap().to_owned();
        for (device, amount) in [(&mut b, 200), (&mut a, 150)] {
            device.save_finance(&id, &opened_revision(device), &savings(amount).to_string(), 456).unwrap();
        }
        let opened = opened_revision(&a);
        assert_eq!(a.get(&id).unwrap().content.version, 2);
        sync(&mut b);
        let conflict = sync(&mut a);
        assert_eq!(conflict.conflicts.len(), 1);
        let original = a.get(&id).unwrap().content;
        assert_eq!(original.version, 2);
        assert_eq!(original.fields["entry"]["amount"], 200.);
        assert_eq!(a.get(&conflict.conflicts[0].copy_id).unwrap().content.fields["entry"]["amount"], 150.);
        let stale = "This record changed. Close and reopen it before trying again.";
        assert_eq!(a.save_finance(&id, &opened, &savings(160).to_string(), 789).unwrap_err().to_string(), stale);
        assert_eq!(a.delete_finance(&id, &opened, 789).unwrap_err().to_string(), stale);
        assert_eq!(a.get(&id).unwrap().content, original);
    }

    #[test]
    fn dates_and_stale_forms() {
        let mut r = Replica::new([0; 32]);
        let mut e = json!({"kind":"Expense","name":"Bill","currency":"CHF","amount":100,"date":"2028-02-30","repeat":"Monthly"});
        assert!(r.save_finance("", "", &e.to_string(), 0).is_err());
        e["date"] = json!("2027-01-31");
        let id = add(&mut r, e.clone());
        let v = revision(&r.get(&id).unwrap().content);
        e["amount"] = json!(50);
        r.save_finance(&id, &v, &e.to_string(), 456).unwrap();
        assert!(r.delete_finance(&id, &v, 789).is_err());
        assert_eq!(report(&r, vec![])["totals"]["expenses"], 50.);
        assert_eq!(shifted(date("2028-01-31").unwrap(), 1).to_string(), "2028-02-29");
    }
}
