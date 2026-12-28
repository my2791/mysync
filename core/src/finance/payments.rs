//! Periodic plans have no due date. Actuals stay separate from projected flows.
use super::{date, normalized, refused, Date, Duration, Entry, Month, Replica, Result, PURCHASE};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub(super) struct Period {
    start: String,
    amount: f64,
    complete: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct History {
    pub monthly: f64,
    pub simulated: f64,
    pub average: Option<f64>,
    pub last12: Option<f64>,
    periods: Vec<Period>,
}

impl Entry {
    pub(super) fn periodic(&self) -> bool {
        matches!(self.kind.as_str(), "Income" | "Expense") && self.repeat != "Once"
    }

    pub(super) fn event(&self) -> bool {
        matches!(self.kind.as_str(), "Income" | "Expense") && self.repeat == "Once"
    }

    pub(super) fn actual(&self) -> bool {
        matches!(self.kind.as_str(), "History" | "Purchase")
    }

    fn period(&self, day: Date) -> Date {
        let month = match self.repeat.as_str() {
            "Weekly" => return day - Duration::days(day.weekday().number_days_from_monday().into()),
            "Quarterly" => Month::try_from(1 + (day.month() as u8 - 1) / 3 * 3).unwrap(),
            "Yearly" => Month::January,
            _ => day.month(),
        };
        Date::from_calendar_date(day.year(), month, 1).unwrap()
    }

    fn per_year(&self) -> usize {
        match self.repeat.as_str() {
            "Weekly" => 52,
            "Quarterly" => 4,
            "Yearly" => 1,
            _ => 12,
        }
    }

    pub(super) fn history(&self, today: Date, actuals: &[&Entry], basis: &str) -> Result<History> {
        let current = self.period(today);
        let end = today.replace_day(1).unwrap();
        let start = end.replace_year(end.year() - 1).unwrap();
        let mut totals = BTreeMap::<Date, f64>::new();
        let mut recent = BTreeSet::new();
        let mut last = 0.;
        for entry in actuals {
            let day = date(&entry.date)?;
            if day > today || entry.currency != self.currency || (entry.apple_pay.is_some() && self.kind != "Expense") {
                continue;
            }
            let period = self.period(day);
            *totals.entry(period).or_default() += entry.amount;
            if (start..end).contains(&day) {
                last += entry.amount;
                recent.insert(period);
            }
        }
        let count = totals.range(..current).count();
        let average =
            (count > 0).then(|| totals.range(..current).map(|(_, amount)| amount).sum::<f64>() / count as f64);
        // Missing periods are unknown. Require a year's coverage before substituting actuals.
        let last12 = (recent.len() >= self.per_year()).then_some(last / 12.);
        let periods = totals
            .into_iter()
            .rev()
            .map(|(day, amount)| Period { start: day.to_string(), amount, complete: day < current })
            .collect();
        let monthly = self.amount * self.per_year() as f64 / 12.;
        let simulated = match basis {
            "Average" => average.map(|a| a * self.per_year() as f64 / 12.),
            "Last12" => last12,
            _ => None,
        }
        .unwrap_or(monthly);
        Ok(History { monthly, simulated, average, last12, periods })
    }
}

impl Replica {
    // A remembered assignment is scoped to merchant and currency. Conflicting
    // instructions leave the new purchase available for manual assignment.
    pub(super) fn assign_purchase(&self, entry: &mut Entry) {
        if entry.apple_pay.is_none() || !entry.payment_id.is_empty() || entry.name == "Apple Pay purchase" {
            return;
        }
        let merchant = normalized(&entry.name);
        let mut matches = BTreeSet::new();
        for (_, c, _) in self.live_items().filter(|(_, c, _)| c.kind == PURCHASE) {
            let Some(v) = c.fields.get("entry") else { continue };
            let Some(id) = v["paymentId"].as_str() else { continue };
            if v["applePay"]["remember"] == true
                && v["currency"] == entry.currency
                && v["name"].as_str().is_some_and(|s| normalized(s) == merchant)
                && self.valid_payment(id, entry)
            {
                matches.insert(id);
            }
        }
        if matches.len() == 1 {
            entry.payment_id = matches.first().unwrap().to_string();
        }
    }

    fn valid_payment(&self, id: &str, entry: &Entry) -> bool {
        self.get(id).is_some_and(|i| {
            i.content.fields.get("entry").is_some_and(|p| {
                (p["kind"] == "Expense" || (entry.apple_pay.is_none() && p["kind"] == "Income"))
                    && p["repeat"] != "Once"
                    && p["currency"] == entry.currency
            }) && matches!(i.content.kind.as_str(), super::KIND | super::PERIODIC)
        })
    }

    pub(super) fn check_links(&self, id: &str, entry: &Entry) -> Result<()> {
        if !entry.payment_id.is_empty() && (!entry.actual() || !self.valid_payment(&entry.payment_id, entry)) {
            return Err(refused("Select a periodic payment in the same currency. Apple Pay requires an expense."));
        }
        if entry.apple_pay.as_ref().is_some_and(|p| p.remember)
            && (entry.payment_id.is_empty() || entry.name == "Apple Pay purchase")
        {
            return Err(refused("Choose an expense and a known merchant to remember this assignment."));
        }
        if !id.is_empty()
            && self.has_history(id)
            && self.get(id).is_some_and(|i| {
                i.content.fields.get("entry").is_some_and(|old| {
                    !entry.periodic() || old["kind"] != entry.kind || old["currency"] != entry.currency
                })
            })
        {
            return Err(refused("Remove or reassign history before changing the currency or direction."));
        }
        Ok(())
    }

    pub(super) fn has_history(&self, id: &str) -> bool {
        self.live_items().any(|(_, c, _)| {
            matches!(c.kind.as_str(), PURCHASE | super::HISTORY)
                && c.fields.get("entry").is_some_and(|v| v["paymentId"] == id)
        })
    }
}
