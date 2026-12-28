//! Monthly cash flows, investment returns and loan service in the reporting currency.
use super::{date, refused, Date, Entry, MonthFlow, Plan, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Allow a few rounding steps at the scale of the amounts being compared.
fn tolerance(amount: f64) -> f64 {
    0.000001_f64.max(8. * f64::EPSILON * amount.abs())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Terms {
    kind: String,
    rate: f64,
    frequency: String,
    capitalise: bool,
    #[serde(default)]
    accrued: f64,
    #[serde(default)]
    accrued_date: String,
    repayment: f64,
    maturity: String,
}

impl Terms {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.frequency.as_str(), "Monthly" | "Quarterly" | "Yearly")
            || !(0.0..=100.).contains(&self.rate)
            || !(0.0..=1e15).contains(&self.repayment)
        {
            return Err(refused("Check the annual rate, interest frequency and repayment."));
        }
        if !(0.0..=1e15).contains(&self.accrued) {
            return Err(refused("Enter non-negative accrued interest."));
        }
        if self.accrued > 0. || !self.accrued_date.is_empty() {
            date(&self.accrued_date)?;
        }
        if !self.maturity.is_empty() {
            date(&self.maturity)?;
        }
        if !matches!(self.kind.as_str(), "Lombard" | "Mortgage" | "Personal") {
            return Err(refused("Check the loan type."));
        }
        Ok(())
    }

    pub fn lombard(&self) -> bool {
        self.kind == "Lombard"
    }
}

#[derive(Default)]
pub(super) struct Portfolio {
    unassigned: f64,
    pub investments: f64,
    pub positions: BTreeMap<String, Position>,
}

// One signed balance per account. A standalone loan is always non-positive
// and never receives account payments or credit interest.
#[derive(Clone)]
pub(super) struct Position {
    balance: f64,
    credit_rate: Option<f64>,
    loan: Option<Loan>,
}

#[derive(Clone)]
struct Loan {
    terms: Terms,
    accrued: f64,
    maturity: Option<Date>,
    fx: f64,
}

impl Position {
    pub fn new(entry: &Entry, value: f64, fx: f64) -> Result<Self> {
        let account = entry.kind == "Account";
        let loan = if let Some(terms) = &entry.loan {
            let maturity = if terms.maturity.is_empty() { None } else { Some(date(&terms.maturity)?) };
            Some(Loan { terms: terms.clone(), fx, maturity, accrued: terms.accrued * fx })
        } else {
            None
        };
        Ok(Self {
            balance: if account { value } else { -value },
            credit_rate: account.then_some(entry.credit_rate / 1200.),
            loan,
        })
    }

    fn principal(&self) -> f64 {
        (-self.balance).max(0.)
    }

    fn can_borrow(&self, today: Date) -> bool {
        self.loan.as_ref().is_some_and(|l| l.terms.lombard() && l.maturity.is_none_or(|d| d > today))
    }

    fn accrue(&mut self, rate: Option<f64>, result: &mut Projection) {
        let principal = self.principal();
        if let Some(loan) = &mut self.loan {
            let interest = principal * rate.unwrap_or(loan.terms.rate) / 1200.;
            loan.accrued += interest;
            result.interest += interest;
        }
        if let Some(rate) = self.credit_rate {
            self.balance += self.balance.max(0.) * rate;
        }
    }

    fn service(&mut self, month: usize, end: Date, capitalise: Option<bool>, result: &mut Projection) -> f64 {
        let principal = self.principal();
        let Some(loan) = &mut self.loan else { return 0. };
        let interval = match loan.terms.frequency.as_str() {
            "Quarterly" => 3,
            "Yearly" => 12,
            _ => 1,
        };
        let mature = loan.maturity.is_some_and(|d| d < end);
        let mut payment = if mature { principal } else { principal.min(loan.terms.repayment * loan.fx) };
        self.balance += payment;
        let account = self.credit_rate.is_some();
        if month.is_multiple_of(interval) || mature || (!account && self.balance == 0.) {
            let posted = std::mem::take(&mut loan.accrued);
            if (account && !mature) || (self.balance < 0. && capitalise.unwrap_or(loan.terms.capitalise)) {
                // Only the part that takes the account below zero increases debt.
                result.capitalised += (posted - self.balance.max(0.)).max(0.);
                self.balance -= posted;
            } else {
                payment += posted;
            }
        }
        payment
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Projection {
    points: Vec<f64>,
    shortfall: Option<usize>,
    drawn: f64,
    interest: f64,
    capitalised: f64,
    debt: f64,
    balances: BTreeMap<String, f64>,
    pub service: f64,
}

impl Portfolio {
    pub fn cash(&self) -> f64 {
        self.unassigned + self.positions.values().map(|p| p.balance.max(0.)).sum::<f64>()
    }

    pub fn debt(&self) -> f64 {
        self.positions.values().map(|p| p.principal() + p.loan.as_ref().map_or(0., |l| l.accrued)).sum()
    }

    fn worth(&self) -> f64 {
        self.cash() + self.investments - self.debt()
    }

    // Cover pooled costs from unassigned cash, then positive balances pro rata.
    fn spend_cash(&mut self) {
        if self.unassigned >= 0. {
            return;
        }
        let available: f64 = self.positions.values().map(|p| p.balance.max(0.)).sum();
        if available > 0. {
            let spent = (-self.unassigned).min(available);
            for position in self.positions.values_mut().filter(|p| p.balance > 0.) {
                position.balance *= 1. - spent / available;
            }
            self.unassigned += spent;
        }
    }

    pub fn project(mut self, plan: &Plan, dates: &[Date], flows: &[MonthFlow], scenario: bool) -> Projection {
        let mut result = Projection::default();
        result.points.push(self.worth());
        let spending = if scenario { plan.spending / 100. } else { 1. };
        let growth = (1. + plan.growth / 100.).powf(1. / 12.);
        let funding = if scenario { plan.funding.as_str() } else { "" };
        for (i, flow) in flows.iter().enumerate() {
            let month = i + 1;
            if scenario && plan.shock > 0. && month == plan.shock_month.clamp(1, flows.len()) {
                self.investments *= 1. - plan.shock / 100.;
            }
            let rate = |id: &str| if scenario { plan.loan_rates.get(id).copied() } else { None };
            // Account interest uses the opening balance. Apply the month's
            // net payments once, then post any interest due to that same account.
            for (id, position) in &mut self.positions {
                if position.credit_rate.is_some() {
                    position.accrue(rate(id), &mut result);
                }
            }
            let inflation = (1. + plan.inflation / 100.).powf(i as f64 / 12.);
            for (id, amounts) in &flow.by_account {
                let net = amounts.income - amounts.once - amounts.expense * inflation * spending;
                if let Some(position) = self.positions.get_mut(id) {
                    let before = position.principal();
                    position.balance += net;
                    if position.can_borrow(dates[i]) {
                        result.drawn += (position.principal() - before).max(0.);
                    } else if position.balance < 0. {
                        self.unassigned += position.balance;
                        position.balance = 0.;
                    }
                } else {
                    // Payments stay independently selectable when an account is excluded.
                    self.unassigned += net;
                }
            }
            if !funding.is_empty() && plan.draw == 0. {
                self.spend_cash();
            }
            if let Some(position) = self.positions.get_mut(funding).filter(|p| p.can_borrow(dates[i])) {
                let draw = if plan.draw > 0. {
                    plan.draw * position.loan.as_ref().unwrap().fx
                } else {
                    (-self.unassigned).max(0.)
                };
                result.drawn += (draw - position.balance.max(0.)).max(0.);
                self.unassigned += draw;
                position.balance -= draw;
            }
            self.investments *= growth;
            for (id, position) in &mut self.positions {
                if position.credit_rate.is_none() {
                    // Standalone lines accrue on draws immediately, as before.
                    position.accrue(rate(id), &mut result);
                }
                let capitalise = if id == funding { plan.capitalise } else { None };
                let payment = position.service(month, dates[month], capitalise, &mut result);
                if i == 0 {
                    result.service += payment;
                }
                self.unassigned -= payment;
            }
            self.spend_cash();
            if self.unassigned < 0. {
                let needed = -self.unassigned;
                if needed > self.investments + tolerance(needed) {
                    result.shortfall = Some(month);
                    break;
                }
                self.investments = (self.investments - needed).max(0.);
                self.unassigned = 0.;
            }
            result.points.push(self.worth());
        }
        result.debt = self.debt();
        for (id, position) in self.positions {
            if position.credit_rate.is_some() {
                result.balances.insert(id, position.balance);
            }
        }
        result
    }
}
