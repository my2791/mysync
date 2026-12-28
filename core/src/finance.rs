//! Snapshot balances and planned cash flows. A price and its currency, or
//! a payment and its schedule, must survive a conflict as a single unit.
use crate::{Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use time::{Date, Duration, Month};

mod loans;
mod payments;
use loans::{Portfolio, Position, Terms};

const KIND: &str = "finance";
// Older clients must skip historical purchases instead of treating them as scheduled flows.
const PURCHASE: &str = "finance-purchase";
const PERIODIC: &str = "finance-periodic";
const EVENT: &str = "finance-event";
const HISTORY: &str = "finance-history";

fn finance_kind(kind: &str) -> bool {
    matches!(kind, KIND | PURCHASE | PERIODIC | EVENT | HISTORY)
}

#[derive(Serialize, Deserialize, Clone)]
struct ApplePay {
    at: i64, // Unix milliseconds, independent of the device's current time zone.
    #[serde(default)]
    card: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    reference: String,
    #[serde(default)]
    remember: bool,
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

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
    #[serde(default, rename = "creditRate")]
    credit_rate: f64,
    #[serde(default, alias = "paymentAccount")]
    account: String,
    #[serde(default, rename = "paymentId", skip_serializing_if = "String::is_empty")]
    payment_id: String,
    // Snapshot, history or event date. Legacy start dates are retained for older clients.
    #[serde(default)]
    date: String,
    #[serde(default)]
    repeat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loan: Option<Terms>,
    #[serde(default, rename = "applePay", skip_serializing_if = "Option::is_none")]
    apple_pay: Option<ApplePay>,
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
    fn storage_kind(&self) -> &'static str {
        if self.apple_pay.is_some() {
            PURCHASE
        } else if self.kind == "History" {
            HISTORY
        } else if self.event() {
            EVENT
        } else if self.periodic() && self.date.is_empty() {
            PERIODIC
        } else {
            KIND
        }
    }

    fn accepts_storage(&self, kind: &str) -> bool {
        self.storage_kind() == kind || (kind == KIND && self.event())
    }

    fn duplicate(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (&self.apple_pay, &other.apple_pay) else { return false };
        if !a.reference.trim().is_empty() && !b.reference.trim().is_empty() {
            return a.reference.trim() == b.reference.trim();
        }
        a.at.abs_diff(b.at) <= 120_000
            && self.amount == other.amount
            && self.currency == other.currency
            && normalized(&self.name) == normalized(&other.name)
            && normalized(&a.card) == normalized(&b.card)
    }

    fn validate(&self) -> Result<()> {
        if self.currency.len() != 3 || !self.currency.bytes().all(|c| c.is_ascii_uppercase()) {
            return Err(refused("Use a three-letter currency code."));
        }
        if (self.name.trim().is_empty() && self.kind != "History") || self.name.len() > 300 {
            return Err(refused("Enter a short name."));
        }
        if self.kind == "Account" {
            if !(-1e15..=1e15).contains(&self.amount) || !(0.0..=100.).contains(&self.credit_rate) {
                return Err(refused("Check the cash balance and credit interest rate."));
            }
            if self.amount < 0. && self.loan.is_none() {
                return Err(refused("Enter the borrowing terms for a negative balance."));
            }
            if let Some(terms) = &self.loan {
                if !terms.lombard() {
                    return Err(refused("Check the account borrowing terms."));
                }
                terms.validate()?;
            }
        } else {
            if !(0.0..=1e15).contains(&self.amount)
                || (!self.periodic() && !matches!(self.kind.as_str(), "Loan" | "History") && self.amount < 1e-15)
            {
                return Err(refused("Enter a positive amount."));
            }
            if self.kind != "Loan" && self.loan.is_some() {
                return Err(refused("Loan terms require a loan or account."));
            }
        }
        if !matches!(self.kind.as_str(), "Investment" | "Income" | "Expense") && !self.account.is_empty() {
            return Err(refused("Only investments and payments can link to an account."));
        }
        if self.apple_pay.is_some() != (self.kind == "Purchase") {
            return Err(refused("Check the purchase source."));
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
            "Purchase" => {
                date(&self.date)?;
                let pay = self.apple_pay.as_ref().unwrap();
                if !(1..=253402300799999).contains(&pay.at)
                    || !matches!(self.repeat.as_str(), "" | "Once")
                    || [&pay.card, &pay.label, &pay.reference].iter().any(|s| s.len() > 300)
                {
                    return Err(refused("Check the purchase time, card, label and reference."));
                }
            }
            "Rate" if self.currency != "CHF" => (),
            "History" => {
                date(&self.date)?;
                if self.payment_id.is_empty() {
                    return Err(refused("Select a payment for this history entry."));
                }
            }
            "Income" | "Expense" => {
                if self.event() || !self.date.is_empty() {
                    date(&self.date)?;
                }
                if !matches!(self.repeat.as_str(), "Once" | "Weekly" | "Monthly" | "Quarterly" | "Yearly") {
                    return Err(refused("Choose a payment schedule."));
                }
            }
            _ => return Err(refused("Check the entry type and currency.")),
        }
        Ok(())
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
    basis: String,
    #[serde(default)]
    funding: String,
    #[serde(default)]
    draw: f64,
    capitalise: Option<bool>,
    #[serde(default)]
    shock: f64,
    #[serde(default, rename = "shockMonth")]
    shock_month: usize,
    #[serde(default, rename = "loanRates")]
    loan_rates: BTreeMap<String, f64>,
}

#[derive(Default, Clone)]
struct MonthFlow {
    total: CashFlow,
    by_account: BTreeMap<String, CashFlow>,
}

impl MonthFlow {
    fn add(&mut self, e: &Entry, account: &str, value: f64) {
        let target = self.by_account.entry(account.to_owned()).or_default();
        for amounts in [&mut self.total, target] {
            match e.kind.as_str() {
                "Income" => amounts.income += value,
                _ if e.event() => amounts.once += value,
                _ => amounts.expense += value,
            }
        }
    }
}

#[derive(Default, Clone)]
struct CashFlow {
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
    fn check_finance(&self, id: &str, expected: &str) -> Result<String> {
        if let Some(i) = self.get(id).filter(|i| finance_kind(&i.content.kind) && revision(&i.content) == expected) {
            Ok(i.content.kind)
        } else {
            Err(refused("This record changed. Close and reopen it before trying again."))
        }
    }

    /// An empty ID on return means a duplicate purchase was skipped.
    pub fn save_finance(&mut self, id: &str, expected: &str, input: &str, now: i64) -> Result<String> {
        let mut entry: Entry = serde_json::from_str(input).map_err(|_| refused("Check the values."))?;
        entry.validate()?;
        if id.is_empty() {
            self.assign_purchase(&mut entry);
        }
        self.check_links(id, &entry)?;
        if !entry.account.is_empty()
            && !self.get(&entry.account).is_some_and(|i| {
                i.content.kind == KIND && i.content.fields.get("entry").is_some_and(|e| e["kind"] == "Account")
            })
        {
            return Err(refused("Select an existing account."));
        }
        // Earlier clients reject the entire report if a payment has an
        // investment's "account" field. They can ignore a new key on disk.
        let mut stored = json!(entry);
        if matches!(entry.kind.as_str(), "Income" | "Expense") && !entry.account.is_empty() {
            let fields = stored.as_object_mut().unwrap();
            fields.remove("account");
            fields.insert("paymentAccount".into(), json!(entry.account));
        }
        let fields = [("entry".to_owned(), stored)].into_iter().collect();
        if id.is_empty() {
            // Check and insert under the same replica lock, including unsynced imports.
            if entry.apple_pay.is_some()
                && self.live_items().any(|(_, c, _)| {
                    c.kind == PURCHASE
                        && c.fields
                            .get("entry")
                            .and_then(|v| serde_json::from_value::<Entry>(v.clone()).ok())
                            .is_some_and(|old| entry.duplicate(&old))
                })
            {
                return Ok(String::new());
            }
            self.create(entry.storage_kind(), fields, now)
        } else {
            if !entry.accepts_storage(&self.check_finance(id, expected)?) {
                return Err(refused("Cannot change the record source."));
            }
            self.update(id, fields, now)?;
            Ok(id.into())
        }
    }

    pub fn delete_finance(&mut self, id: &str, expected: &str, now: i64) -> Result<()> {
        self.check_finance(id, expected)?;
        if self.has_history(id) {
            return Err(refused("Remove or reassign this payment’s history before deleting it."));
        }
        if self.live_items().any(|(_, c, _)| {
            finance_kind(&c.kind)
                && c.fields.get("entry").is_some_and(|e| e["account"] == id || e["paymentAccount"] == id)
        }) {
            return Err(refused("Unlink the investments and payments in this account first."));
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
            || plan.loan_rates.values().any(|r| !(0.0..=100.).contains(r))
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
        let mut event_issues = BTreeSet::new();
        for (id, content, _) in self.live_items().filter(|(_, c, _)| finance_kind(&c.kind)) {
            let entry: Entry = serde_json::from_value(content.fields.get("entry").cloned().unwrap_or_default())
                .map_err(|_| refused("Unknown finance record."))?;
            entry.validate()?;
            let conflict = content.conflict_of.as_ref().is_some_and(|original| self.get(original).is_some());
            if !entry.accepts_storage(&content.kind) {
                return Err(refused("Unknown finance record source."));
            }
            if conflict && !entry.actual() && !entry.event() {
                issues.insert("Resolve conflict copies before using totals.".to_string());
            }
            if entry.kind == "Rate" && rates.insert(entry.currency.clone(), entry.amount).is_some() {
                issues.insert(format!("Remove duplicate {} rates.", entry.currency));
            }
            entries.push((id, revision(content), conflict, entry));
        }
        let mut actuals: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for (_, _, conflict, e) in &entries {
            if e.actual() && !conflict && !e.payment_id.is_empty() {
                actuals.entry(&e.payment_id).or_default().push(e);
            }
        }
        let accounts: BTreeSet<_> =
            entries.iter().filter(|(_, _, _, e)| e.kind == "Account").map(|(id, ..)| *id).collect();
        let funding = entries.iter().any(|(id, _, _, e)| {
            *id == plan.funding && !plan.excluded.contains(*id) && e.loan.as_ref().is_some_and(Terms::lombard)
        });
        let mut liquidity = 0.;
        let mut rows = vec![];
        for &(id, ref revision, conflict, ref e) in &entries {
            let included = !plan.excluded.contains(id);
            let event = if e.event() {
                let d = date(&e.date)?;
                (included && d >= today && d < dates[months as usize]).then(|| dates.partition_point(|v| *v <= d) - 1)
            } else {
                None
            };
            let history = if e.periodic() {
                Some(e.history(today, actuals.get(id).map(Vec::as_slice).unwrap_or_default(), &plan.basis)?)
            } else {
                None
            };
            let problems = if e.event() { &mut event_issues } else { &mut issues };
            if event.is_some() && conflict {
                problems.insert("Resolve conflicting events before using the simulation.".to_owned());
            }
            let mut fx = 1.;
            if !e.actual() && (!e.event() || event.is_some()) && e.kind != "Rate" && e.currency != plan.currency {
                for code in [&e.currency, &plan.currency] {
                    if !rates.contains_key(code) {
                        problems.insert(format!("Add a {code} exchange rate."));
                    }
                }
                fx = rates.get(&e.currency).unwrap_or(&1.) / rates.get(&plan.currency).unwrap_or(&1.);
            }
            let mut value = e.amount * fx;
            if (!e.event() || event.is_some()) && !e.account.is_empty() && !accounts.contains(e.account.as_str()) {
                problems.insert(format!("Check the missing account for {}.", e.name));
            }
            match e.kind.as_str() {
                "Rate" | "Purchase" | "History" => (),
                "Account" | "Loan" => {
                    if e.kind == "Account" {
                        liquidity += value;
                    }
                    let position = Position::new(e, value, fx)?;
                    if included {
                        scenario.positions.insert(id.into(), position.clone());
                    }
                    baseline.positions.insert(id.into(), position);
                }
                "Investment" => {
                    value *= e.units;
                    baseline.investments += value;
                    if included {
                        scenario.investments += value;
                    }
                }
                _ => {
                    // Resolve automatic payments before exclusions so toggling an
                    // account cannot silently redirect a salary to a different bank.
                    let account = if e.account.is_empty() && accounts.len() == 1 {
                        *accounts.first().unwrap()
                    } else {
                        e.account.as_str()
                    };
                    // Explicit funding can cover automatic expenses, never
                    // override a manually selected payment account.
                    let pooled = funding
                        && e.kind == "Expense"
                        && e.account.is_empty()
                        && (plan.funding != account || plan.draw > 0.);
                    let target = if pooled { "" } else { account };
                    if let Some(stats) = &history {
                        for (base, simulation) in flows.iter_mut().zip(&mut selected) {
                            base.add(e, account, stats.monthly * fx);
                            if included {
                                simulation.add(e, target, stats.simulated * fx);
                            }
                        }
                    } else if let Some(i) = event {
                        selected[i].add(e, target, value);
                    }
                }
            }
            rows.push(json!({"id": id, "revision": revision, "conflict": conflict,
                "entry":e,"history":history,"value":value}));
        }
        let cash = baseline.cash();
        let stocks = baseline.investments;
        let f = &flows[0].total;
        let totals = issues.is_empty().then(|| {
            let debt = baseline.debt();
            let current = baseline.project(&plan, &dates, &flows, false);
            json!({"cash":cash,"stocks":stocks,"debt":debt,"liquidity":liquidity,
                "income":f.income,"expenses":f.expense+f.once+current.service,
                "baseline":current,"scenario":scenario.project(&plan, &dates, &selected, true)})
        });
        Ok(json!({"rows":rows,"issues":issues,"eventIssues":event_issues,"totals":totals}).to_string())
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

    fn lombard(amount: f64) -> Value {
        json!({"kind":"Loan","name":"Credit","amount":amount,"currency":"CHF",
            "loan":{"kind":"Lombard","rate":0,"variable":true,"frequency":"Monthly","capitalise":false,
            "repayment":0,"maturity":""}})
    }

    fn simulate(r: &Replica, changes: Value) -> Value {
        let mut plan = json!({"today":"2028-01-31","years":1,"currency":"CHF","growth":0,"inflation":0,"spending":100,"excluded":[]});
        plan.as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        serde_json::from_str::<Value>(&r.finance_report(&plan.to_string()).unwrap()).unwrap()["totals"].take()
    }

    #[test]
    fn apple_pay_history_syncs_without_changing_plans_or_requiring_fx() {
        let mut r = Replica::new([1; 32]);
        add(
            &mut r,
            json!({"kind":"Expense","name":"Coffee","amount":4.5,"currency":"CHF","date":"2028-01-31","repeat":"Once"}),
        );
        let before = report(&r, vec![]);
        let mut purchase = json!({"kind":"Purchase","name":"Coffee","amount":4.5,"currency":"EUR","date":"2028-01-31",
            "applePay":{"card":"Travel","label":"Food","at":1832889600000_i64}});
        let id = add(&mut r, purchase.clone());
        assert!(!id.is_empty());
        let after = report(&r, vec![]);
        assert_eq!(before["totals"], after["totals"]);
        assert_eq!(after["issues"], json!([]));
        let row = after["rows"].as_array().unwrap().iter().find(|v| v["id"] == id).unwrap();
        assert!(row["next"].is_null());
        let rev = row["revision"].as_str().unwrap();
        purchase["applePay"]["label"] = json!("Breakfast");
        r.save_finance(&id, rev, &purchase.to_string(), 456).unwrap();
        assert!(r.delete_finance(&id, rev, 789).is_err());
        let mut server = crate::replica::testing::MemoryServer::default();
        let mut other = Replica::new([1; 32]);
        for device in [&mut r, &mut other] {
            let response = server.sync(&device.begin_sync().unwrap());
            device.finish_sync(&response).unwrap();
        }
        let item = other.get(&id).unwrap().content;
        assert_eq!(item.fields["entry"]["applePay"]["label"], "Breakfast");
        assert!(add(&mut other, purchase.clone()).is_empty());
        other.delete_finance(&id, &revision(&item), 789).unwrap();
        assert!(!add(&mut other, purchase).is_empty());
    }

    #[test]
    fn apple_pay_retries_use_reference_or_short_time_window() {
        let mut r = Replica::new([1; 32]);
        let p = json!({"kind":"Purchase","name":"Corner Shop","amount":12.45,"currency":"CHF","date":"2028-01-31",
            "applePay":{"card":"Daily","at":1832889600000_i64}});
        add(&mut r, p.clone());
        let mut retry = p.clone();
        retry["name"] = json!("  corner   SHOP");
        retry["date"] = json!("2028-01-30");
        retry["applePay"] = json!({"card":"daily ","at":1832889480000_i64,"label":"Lunch"});
        assert!(add(&mut r, retry.clone()).is_empty());
        retry["applePay"]["at"] = json!(1832889479999_i64);
        assert!(!add(&mut r, retry).is_empty());
        for (path, value) in [
            ("/amount", json!(12.46)),
            ("/currency", json!("EUR")),
            ("/name", json!("Cafe")),
            ("/applePay/card", json!("Work")),
        ] {
            let mut different = p.clone();
            *different.pointer_mut(path).unwrap() = value;
            assert!(!add(&mut r, different).is_empty());
        }
        let mut r = Replica::new([1; 32]);
        let mut tagged = p.clone();
        for reference in ["a", "b"] {
            tagged["applePay"]["reference"] = json!(reference);
            assert!(!add(&mut r, tagged.clone()).is_empty());
        }
        tagged["applePay"]["at"] = json!(1832889900000_i64);
        assert!(add(&mut r, tagged).is_empty());
        for (path, value) in [
            ("/kind", json!("Account")),
            ("/applePay", Value::Null),
            ("/amount", json!(-1)),
            ("/applePay/at", json!(0)),
        ] {
            let mut invalid = p.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(r.save_finance("", "", &invalid.to_string(), 123).is_err());
        }
    }

    #[test]
    fn snapshot_dates_are_metadata_and_survive_sync() {
        let mut r = Replica::new([1; 32]);
        let bank = add(&mut r, json!({"kind":"Account","name":"Cash","amount":200,"currency":"CHF"}));
        let fund = add(
            &mut r,
            json!({"kind":"Investment","name":"Fund","symbol":"VT","amount":100,"units":10,"currency":"CHF"}),
        );
        let line = add(&mut r, lombard(100.));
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
    fn periodic_amounts_are_monthly_and_events_only_change_the_scenario() {
        let mut r = Replica::new([1; 32]);
        add(&mut r, json!({"kind":"Income","name":"Salary","amount":2000,"currency":"CHF","repeat":"Monthly"}));
        for (repeat, amount) in [("Yearly", 1200), ("Quarterly", 300), ("Weekly", 120)] {
            add(&mut r, json!({"kind":"Expense","name":"Bill","amount":amount,"currency":"CHF","repeat":repeat}));
        }
        let event = add(
            &mut r,
            json!({"kind":"Expense","name":"Trip","amount":500,"currency":"CHF","repeat":"Once","date":"2028-02-29"}),
        );
        add(
            &mut r,
            json!({"kind":"Income","name":"Bonus","amount":100,"currency":"CHF","repeat":"Once","date":"2028-02-29"}),
        );
        add(
            &mut r,
            json!({"kind":"Income","name":"Past","amount":999,"currency":"EUR","repeat":"Once","date":"2027-02-28"}),
        );
        let t = simulate(&r, json!({}));
        assert_eq!(t["expenses"], 720.);
        assert_eq!(t["baseline"]["points"][12], 15360.);
        assert_eq!(t["scenario"]["points"][1], 1280.);
        assert_eq!(t["scenario"]["points"][2], 2160.);
        assert_eq!(t["scenario"]["points"][12], 14960.);
        assert_eq!(simulate(&r, json!({"excluded":[event]}))["scenario"]["points"][12], 15460.);
    }

    #[test]
    fn legacy_dates_and_event_rate_gaps_do_not_block_the_monthly_plan() {
        let mut r = Replica::new([1; 32]);
        let old =
            json!({"kind":"Income","name":"Pay","currency":"CHF","amount":500,"date":"2029-01-01","repeat":"Monthly"});
        let id = r.create(KIND, [("entry".to_string(), old)].into_iter().collect(), 123).unwrap();
        let event =
            json!({"kind":"Expense","name":"Trip","currency":"EUR","amount":200,"date":"2028-03-01","repeat":"Once"});
        let trip = r.create(KIND, [("entry".to_string(), event)].into_iter().collect(), 123).unwrap();
        let data = report(&r, vec![]);
        assert_eq!(data["totals"]["income"], 500.);
        assert_eq!(data["eventIssues"], json!(["Add a EUR exchange rate."]));
        assert_eq!(report(&r, vec![trip.clone()])["eventIssues"], json!([]));
        for row in data["rows"].as_array().unwrap() {
            let key = row["id"].as_str().unwrap();
            assert!(key == id || key == trip);
            let mut edited = row["entry"].clone();
            edited["currency"] = json!("CHF");
            r.save_finance(key, row["revision"].as_str().unwrap(), &edited.to_string(), 456).unwrap();
        }
        let t = simulate(&r, json!({}));
        assert_eq!(t["baseline"]["points"][12], 6000.);
        assert_eq!(t["scenario"]["points"][12], 5800.);
    }

    #[test]
    fn history_groups_periods_including_explicit_zero_but_skips_gaps_and_current_period() {
        let mut r = Replica::new([1; 32]);
        let id = add(&mut r, json!({"kind":"Income","name":"Pay","currency":"CHF","amount":75,"repeat":"Monthly"}));
        for (date, amount) in [("2027-09-10", 40), ("2027-09-12", 60), ("2027-12-15", 0), ("2028-01-03", 900)] {
            add(
                &mut r,
                json!({"kind":"History","paymentId":id,"name":"","currency":"CHF","amount":amount,"date":date}),
            );
        }
        let data = report(&r, vec![]);
        let row = data["rows"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap();
        let stats = &row["history"];
        assert_eq!(stats["periods"][0]["complete"], false);
        assert_eq!(stats["periods"][2]["amount"], 100.);
        assert_eq!(stats["average"], 50.);
        assert!(stats["last12"].is_null());
        assert_eq!(data["totals"]["income"], 75.);
        assert_eq!(simulate(&r, json!({"basis":"Average"}))["scenario"]["points"][12], 600.);
        assert_eq!(simulate(&r, json!({"basis":"Last12"}))["scenario"]["points"][12], 900.);
        assert!(r.delete_finance(&id, row["revision"].as_str().unwrap(), 567).is_err());
        let mut invalid = row["entry"].clone();
        invalid["currency"] = json!("USD");
        assert!(r.save_finance(&id, row["revision"].as_str().unwrap(), &invalid.to_string(), 567).is_err());
        for month in 1..=12 {
            add(
                &mut r,
                json!({"kind":"History","paymentId":id,"name":"","currency":"CHF","amount":10,"date":format!("2027-{month:02}-01")}),
            );
        }
        assert!(
            (simulate(&r, json!({"basis":"Last12"}))["scenario"]["points"][12].as_f64().unwrap() - 220.).abs() < 1e-6
        );
    }

    #[test]
    fn apple_pay_assignments_are_expense_only_and_reuse_a_remembered_merchant() {
        let mut r = Replica::new([1; 32]);
        let id = add(&mut r, json!({"kind":"Expense","name":"Food","amount":100,"repeat":"Yearly","currency":"CHF"}));
        let pay = add(&mut r, json!({"kind":"Income","name":"Job","amount":900,"repeat":"Monthly","currency":"CHF"}));
        let mut purchase = json!({"kind":"Purchase","name":"Cafe","currency":"CHF","amount":10,"date":"2027-10-12","paymentId":pay,
            "applePay":{"at":1823300000000_i64,"remember":true}});
        assert!(r.save_finance("", "", &purchase.to_string(), 123).is_err());
        purchase["paymentId"] = json!(id);
        let first = add(&mut r, purchase.clone());
        assert!(add(&mut r, purchase.clone()).is_empty());
        purchase["paymentId"] = json!("");
        purchase["applePay"] = json!({"at":1823400000000_i64});
        purchase["name"] = json!(" CAFE ");
        let second = add(&mut r, purchase);
        let data = report(&r, vec![]);
        let rows = data["rows"].as_array().unwrap();
        let row = |key: &str| rows.iter().find(|r| r["id"] == key).unwrap();
        assert_eq!(row(&second)["entry"]["paymentId"], id);
        assert_eq!(row(&id)["history"]["average"], 20.);
        let mut unlinked = row(&first)["entry"].clone();
        unlinked["paymentId"] = json!("");
        unlinked["applePay"]["remember"] = json!(false);
        r.save_finance(&first, row(&first)["revision"].as_str().unwrap(), &unlinked.to_string(), 456).unwrap();
        assert!(
            (simulate(&r, json!({"basis":"Average"}))["scenario"]["points"][12].as_f64().unwrap() - 10790.).abs()
                < 1e-6
        );
    }

    #[test]
    fn salary_pays_off_lombard_then_earns_credit_interest() {
        let mut r = Replica::new([1; 32]);
        let mut bank = lombard(-700000.);
        bank["kind"] = json!("Account");
        bank["creditRate"] = json!(0.125);
        bank["loan"]["rate"] = json!(1.75);
        let id = add(&mut r, bank);
        add(&mut r, json!({"kind":"Investment","name":"Shares","amount":100,"units":10000,"currency":"CHF"}));
        let job = add(
            &mut r,
            json!({"kind":"Income","name":"Salary","amount":10000,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
        );
        let t = simulate(&r, json!({"years":7,"excluded":[job]}));
        let p = &t["baseline"];
        let balance = |month: usize| p["points"][month].as_f64().unwrap() - 1000000.;
        assert!((balance(1) + 691020.83333).abs() < 0.001);
        assert!((balance(12) + 591381.54020).abs() < 0.001);
        assert!(balance(73) < 0.);
        assert!((balance(74) - 1097.50532).abs() < 0.001);
        assert!((balance(75) - balance(74) * (1. + 0.125 / 1200.) - 10000.).abs() < 1e-6);
        assert_eq!(p["debt"], 0.);
        assert!((p["balances"][&id].as_f64().unwrap() - balance(84)).abs() < 1e-6);
        assert!(t["scenario"]["debt"].as_f64().unwrap() > 700000.);
        assert_eq!(t["debt"], 700000.);
        assert_eq!(t["liquidity"], -700000.);
    }

    #[test]
    fn linked_payments_use_the_selected_balance_and_leave_other_debt_alone() {
        let mut r = Replica::new([1; 32]);
        let mut account = lombard(-100.);
        account["kind"] = json!("Account");
        let bank = add(&mut r, account);
        let savings =
            add(&mut r, json!({"kind":"Account","name":"Savings","amount":250,"currency":"CHF","creditRate":12}));
        let separate = add(&mut r, lombard(700.));
        add(&mut r, json!({"kind":"Rate","name":"USD","amount":0.8,"currency":"USD"}));
        let mut pay = json!({"kind":"Income","name":"Salary","amount":250,"currency":"USD","date":"2028-01-31","repeat":"Monthly","account":separate});
        assert!(r.save_finance("", "", &pay.to_string(), 123).is_err());
        pay["account"] = json!(bank);
        let job = add(&mut r, pay);
        let saved = r.get(&job).unwrap().content;
        assert_eq!(saved.fields["entry"]["paymentAccount"], bank);
        assert!(saved.fields["entry"].get("account").is_none());
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","amount":150,"currency":"CHF","date":"2028-01-31","repeat":"Monthly","account":bank}),
        );
        add(
            &mut r,
            json!({"kind":"Expense","name":"Trip","amount":60,"currency":"CHF","date":"2028-01-31","repeat":"Once","account":bank}),
        );
        let t = simulate(&r, json!({"spending":200, "funding":bank}));
        assert_eq!(t["income"], 200.);
        assert_eq!(t["expenses"], 150.);
        assert_eq!(t["baseline"]["balances"][&bank], 500.);
        assert_eq!(t["baseline"]["debt"], 700.);
        assert_eq!(t["scenario"]["balances"][&bank], -1360.);
        assert_eq!(t["scenario"]["drawn"], 1260.);
        assert_eq!(t["scenario"]["debt"], 2060.);
        assert!((t["scenario"]["balances"][&savings].as_f64().unwrap() - 250. * 1.01_f64.powi(12)).abs() < 1e-6);
        let off = simulate(&r, json!({"excluded":[bank]}));
        assert_eq!(off["scenario"]["debt"], 700.);
        assert_eq!(off["scenario"]["balances"][&bank], Value::Null);
        // First month needs 10 from savings, then 11 months of unassigned surplus.
        let expected = (250. * 1.01 - 10.) * 1.01_f64.powi(11) + 11. * 50. - 700.;
        assert!((off["scenario"]["points"][12].as_f64().unwrap() - expected).abs() < 1e-6);
        assert_eq!(simulate(&r, json!({"excluded":[job]}))["scenario"]["debt"], 2660.);
        assert!(r.delete_finance(&bank, &revision(&r.get(&bank).unwrap().content), 456).is_err());
    }

    #[test]
    fn funding_uses_positive_cash_before_drawing_the_remaining_deficit() {
        let mut r = Replica::new([1; 32]);
        let mut account = lombard(50.);
        account["kind"] = json!("Account");
        let id = add(&mut r, account);
        add(&mut r, json!({"kind":"Account","name":"Savings","amount":30,"currency":"CHF"}));
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","amount":200,"currency":"CHF","date":"2028-01-31","repeat":"Once"}),
        );
        let t = simulate(&r, json!({"funding":id}));
        assert!(t["baseline"]["shortfall"].is_null());
        assert_eq!(simulate(&r, json!({}))["scenario"]["shortfall"], 1);
        assert_eq!(t["scenario"]["balances"][&id], -120.);
        assert_eq!(t["scenario"]["drawn"], 120.);
        assert_eq!(t["scenario"]["points"][12], -120.);
    }

    #[test]
    fn posted_interest_crosses_zero_once_and_expenses_can_reopen_credit() {
        let mut r = Replica::new([1; 32]);
        let mut account = lombard(-100.);
        account["kind"] = json!("Account");
        account["loan"]["rate"] = json!(12);
        account["loan"]["frequency"] = json!("Quarterly");
        account["loan"]["accrued"] = json!(4);
        account["loan"]["accruedDate"] = json!("2028-01-31");
        let id = add(&mut r, account);
        add(
            &mut r,
            json!({"kind":"Income","name":"Pay","amount":110,"currency":"CHF","date":"2028-01-31","repeat":"Once","account":id}),
        );
        add(
            &mut r,
            json!({"kind":"Expense","name":"Bill","amount":25,"currency":"CHF","date":"2028-05-01","repeat":"Once","account":id}),
        );
        let t = simulate(&r, json!({}));
        let p = &t["scenario"];
        assert_eq!(p["points"][1], 5.);
        assert_eq!(p["points"][3], 5.);
        assert_eq!(p["points"][4], -20.);
        assert_eq!(p["points"][5], -20.2);
        assert_eq!(p["drawn"], 20.);
        assert_eq!(p["shortfall"], Value::Null);
        assert_eq!(p["balances"][&id].as_f64().unwrap(), -p["debt"].as_f64().unwrap());
        assert!((p["capitalised"].as_f64().unwrap() - (p["interest"].as_f64().unwrap() - 1.)).abs() < 1e-6);
    }

    #[test]
    fn negative_liquidity_is_a_single_debt_and_credit_interest_only_applies_to_deposits() {
        let mut r = Replica::new([1; 32]);
        let mut bank = lombard(-40000.);
        bank["kind"] = json!("Account");
        bank["creditRate"] = json!(0.25);
        bank["loan"]["rate"] = json!(2.);
        bank["loan"]["frequency"] = json!("Yearly");
        let id = add(&mut r, bank.clone());
        let fund = add(
            &mut r,
            json!({"kind":"Investment","name":"Equities","currency":"CHF","account":id,"amount":100,"units":1000}),
        );
        let t = simulate(&r, json!({"loanRates":{id.clone():3},"shock":20}));
        assert_eq!(t["liquidity"], -40000.);
        assert_eq!(t["cash"], 0.);
        assert_eq!(t["debt"], 40000.);
        assert_eq!(t["baseline"]["points"][0], 60000.);
        assert!((t["baseline"]["interest"].as_f64().unwrap() - 800.).abs() < 1e-6);
        assert_eq!(t["scenario"]["interest"], 1200.);
        assert_eq!(t["scenario"]["points"][12], 38800.);
        assert_eq!(simulate(&r, json!({"excluded":[id]}))["scenario"]["points"][12], 100000.);
        assert!(r.delete_finance(&id, &revision(&r.get(&id).unwrap().content), 200).is_err());
        let debt_only = simulate(&r, json!({"excluded":[fund],"funding":id,"capitalise":false}));
        assert_eq!(debt_only["scenario"]["debt"], 40800.);
        assert_eq!(debt_only["scenario"]["points"][12], -40800.);
        bank["amount"] = json!(4800.);
        r.save_finance(&id, &revision(&r.get(&id).unwrap().content), &bank.to_string(), 201).unwrap();
        let paid = simulate(&r, json!({}));
        assert_eq!(paid["debt"], 0.);
        assert_eq!(paid["baseline"]["points"][1], 104801.);
        assert_eq!(paid["baseline"]["interest"], 0.);
    }

    #[test]
    fn old_lombard_terms_do_not_force_sales_or_restrict_draws() {
        let mut r = Replica::new([1; 32]);
        let legacy = json!({"kind":"Loan","name":"Credit","amount":700,"currency":"CHF",
            "loan":{"kind":"Lombard","rate":0,"variable":true,"frequency":"Monthly","capitalise":false,
            "repayment":0,"maturity":"","limit":800,"maxLtv":50,"collateral":["gone"]}});
        let id = r.create(KIND, [("entry".to_string(), legacy)].into_iter().collect(), 123).unwrap();
        let t = simulate(&r, json!({"funding":id,"draw":100}));
        assert_eq!(t["scenario"]["drawn"], 1200.);
        assert_eq!(t["scenario"]["points"][12], -700.);
        assert!(t["scenario"].get("firstCall").is_none());
        let mut plan = json!({"today":"2028-01-31","years":1,"currency":"CHF","growth":0,"inflation":0,"spending":100,"excluded":[]});
        plan["loanRates"] = json!({id:-1});
        assert!(r.finance_report(&plan.to_string()).is_err());
    }

    #[test]
    fn opening_interest_is_owed_once_and_compounds_only_after_posting() {
        let mut r = Replica::new([1; 32]);
        add(&mut r, json!({"kind":"Account","name":"Cash","amount":1000,"currency":"CHF"}));
        add(&mut r, json!({"kind":"Rate","name":"USD","currency":"USD","amount":0.8}));
        let mut loan = lombard(125.);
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
    fn draws_cover_living_costs_without_creating_wealth() {
        let mut r = Replica::new([1; 32]);
        add(&mut r, json!({"kind":"Investment","name":"Fund","amount":100,"units":100,"currency":"CHF"}));
        let id = add(&mut r, lombard(0.));
        let pay = add(
            &mut r,
            json!({"kind":"Income","name":"Pay","amount":75,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
        );
        add(
            &mut r,
            json!({"kind":"Expense","name":"Rent","amount":75,"currency":"CHF","date":"2028-01-31","repeat":"Monthly"}),
        );
        let t = simulate(&r, json!({"funding":id,"excluded":[pay],"loanRates":{id.clone():12},"capitalise":true}));
        assert_eq!(t["baseline"]["points"][12], 10000.);
        let s = &t["scenario"];
        assert_eq!(s["drawn"], 900.);
        let balance = (0..12).fold(0., |balance, _| (balance + 75.) * 1.01);
        assert!((s["debt"].as_f64().unwrap() - balance).abs() < 1e-6);
        assert!((s["points"][12].as_f64().unwrap() - (10000. - balance)).abs() < 1e-6);
        assert_eq!(s["capitalised"], s["interest"]);
        let paid = simulate(&r, json!({"funding":id,"excluded":[pay],"loanRates":{id.clone():12}}));
        assert_eq!(paid["scenario"]["debt"], 900.);
        assert_eq!(paid["scenario"]["interest"], 58.5);
        let fixed = simulate(&r, json!({"funding":id,"draw":200}));
        assert_eq!(fixed["scenario"]["drawn"], 2400.);
        assert_eq!(fixed["scenario"]["points"][12], 10000.);
        assert_eq!(report(&r, vec![])["totals"]["debt"], 0.);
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
        let t = simulate(&r, json!({}));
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
        assert_eq!(t["baseline"]["points"][12], 1200.);
        assert_eq!(t["scenario"]["points"][0], 800.);
        assert_eq!(t["scenario"]["shortfall"], 5);
        assert_eq!(report(&r, vec![])["totals"]["scenario"]["points"][12], 1180.);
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
