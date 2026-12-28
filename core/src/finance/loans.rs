//! Monthly projections in the reporting currency. Pledged holdings move out of
//! the free investment pool so that a sale changes both assets and loan capacity.
use super::{date, refused, Date, MonthFlow, Plan, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// Allow a few rounding steps at the scale of the amounts being compared.
fn tolerance(amount: f64) -> f64 {
    0.000001_f64.max(8. * f64::EPSILON * amount.abs())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Terms {
    kind: String,
    rate: f64,
    variable: bool,
    frequency: String,
    capitalise: bool,
    #[serde(default)]
    accrued: f64,
    #[serde(default)]
    accrued_date: String,
    repayment: f64,
    maturity: String,
    limit: f64,
    max_ltv: f64,
    pub collateral: BTreeSet<String>,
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
        match self.kind.as_str() {
            "Lombard" => {
                if !(1e-15..=1e15).contains(&self.limit) || self.max_ltv <= 0. || self.max_ltv >= 100. {
                    return Err(refused("Enter a positive credit limit and a maximum LTV between 0 and 100%."));
                }
                if self.collateral.is_empty() {
                    return Err(refused("Select an account or investment as collateral."));
                }
            }
            "Mortgage" | "Personal" if self.collateral.is_empty() => (),
            _ => return Err(refused("Check the loan type and collateral.")),
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Portfolio {
    cash: f64,
    pub accounts: BTreeMap<String, f64>,
    pub investments: BTreeMap<String, f64>,
    pub loans: Vec<Loan>,
}

#[derive(Clone)]
pub(super) struct Loan {
    id: String,
    name: String,
    terms: Terms,
    balance: f64,
    accrued: f64,
    pledged_stocks: f64,
    pledged_cash: f64,
    maturity: Option<Date>,
    fx: f64,
}

impl Loan {
    pub fn new(id: &str, name: &str, terms: &Terms, balance: f64, fx: f64) -> Result<Self> {
        let maturity = if terms.maturity.is_empty() { None } else { Some(date(&terms.maturity)?) };
        Ok(Self {
            id: id.into(),
            name: name.into(),
            terms: terms.clone(),
            balance,
            fx,
            maturity,
            pledged_stocks: 0.,
            pledged_cash: 0.,
            accrued: terms.accrued * fx,
        })
    }

    fn lombard(&self) -> bool {
        self.terms.kind == "Lombard"
    }

    fn collateral(&self) -> f64 {
        self.pledged_cash + self.pledged_stocks
    }

    // Withdraw cash before selling securities. Only sales count as forced sales.
    fn release(&mut self, amount: f64) -> f64 {
        let cash = amount.min(self.pledged_cash);
        self.pledged_cash -= cash;
        let sold = (amount - cash).min(self.pledged_stocks);
        self.pledged_stocks -= sold;
        sold
    }

    fn capacity(&self) -> f64 {
        self.collateral() * self.terms.max_ltv / 100.
    }

    fn available(&self, today: Date) -> f64 {
        if !self.lombard() || self.maturity.is_some_and(|d| d <= today) {
            return 0.;
        }
        (self.capacity().min(self.terms.limit * self.fx) - self.balance).max(0.)
    }

    fn ltv(&self) -> Option<f64> {
        if self.collateral() == 0. {
            return None;
        }
        Some(100. * self.balance / self.collateral())
    }

    pub fn snapshot(&self, today: Date) -> serde_json::Value {
        serde_json::json!({"collateral":self.collateral(), "ltv":self.ltv(), "available":self.available(today),
            "call": self.gap() > 0.,
            "overLimit":self.lombard() && self.balance > self.terms.limit * self.fx + tolerance(self.balance)})
    }

    // Interest accrues monthly. Only interest posted at a payment date compounds.
    fn service(&mut self, month: usize, end: Date, shift: f64, capitalise: bool, result: &mut Projection) -> f64 {
        let rate = self.terms.rate + if self.terms.variable { shift } else { 0. };
        let interest = self.balance * rate.max(0.) / 1200.;
        self.accrued += interest;
        result.interest += interest;
        let interval = match self.terms.frequency.as_str() {
            "Quarterly" => 3,
            "Yearly" => 12,
            _ => 1,
        };
        let mature = self.maturity.is_some_and(|d| d < end);
        let principal = if mature { self.balance } else { self.balance.min(self.terms.repayment * self.fx) };
        self.balance -= principal;
        let mut payment = principal;
        if month.is_multiple_of(interval) || self.balance == 0. {
            let mut posted = std::mem::take(&mut self.accrued);
            if capitalise && self.balance > 0. {
                let added = if self.lombard() {
                    posted.min((self.terms.limit * self.fx - self.balance).max(0.))
                } else {
                    posted
                };
                result.capitalised += added;
                self.balance += added;
                posted -= added;
            }
            payment += posted;
        }
        // An existing overdraft above the contractual credit line is due in cash.
        if self.lombard() && self.balance > self.terms.limit * self.fx {
            payment += self.balance - self.terms.limit * self.fx;
            self.balance = self.terms.limit * self.fx;
        }
        payment
    }

    fn gap(&self) -> f64 {
        let gap = self.balance - self.capacity();
        if self.lombard() && gap > tolerance(self.balance) {
            gap
        } else {
            0.
        }
    }

    fn spare(&self) -> f64 {
        if !self.lombard() {
            return 0.;
        }
        (self.collateral() - self.balance * 100. / self.terms.max_ltv).max(0.)
    }

    fn underwater(&self) -> f64 {
        if self.lombard() {
            (self.balance - self.collateral()).max(0.)
        } else {
            0.
        }
    }
}

#[derive(Serialize)]
struct Call {
    month: usize,
    name: String,
    ltv: Option<f64>,
    repayment: f64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Projection {
    points: Vec<f64>,
    shortfall: Option<usize>,
    first_call: Option<Call>,
    calls: usize,
    forced_sales: f64,
    drawn: f64,
    limited: Option<usize>,
    interest: f64,
    capitalised: f64,
    debt: f64,
    available: f64,
    ltv: Option<f64>,
    pub service: f64,
}

impl Portfolio {
    // Each holding can back only one loan. Missing links after sync must not
    // silently inflate borrowing capacity or make the holding disappear.
    pub fn allocate(&mut self, issues: &mut BTreeSet<String>, scenario: bool) {
        // Use the loan name for simultaneous call reporting, never a random ID.
        self.loans.sort_by(|a, b| a.name.cmp(&b.name));
        for loan in &mut self.loans {
            for id in &loan.terms.collateral {
                if let Some(value) = self.investments.remove(id) {
                    loan.pledged_stocks += value;
                } else if let Some(value) = self.accounts.remove(id) {
                    loan.pledged_cash += value;
                } else if !scenario {
                    issues
                        .insert(format!("Check collateral for {}. An asset is missing or already pledged.", loan.name));
                }
            }
        }
        self.cash = self.accounts.values().sum();
    }

    // Only the cash above the required cover is freely withdrawable.
    fn withdraw_cash(&mut self, required: f64) {
        let spendable = |l: &Loan| l.pledged_cash.min(l.spare());
        let total: f64 = self.loans.iter().map(spendable).sum();
        if total > 0. && self.cash < required {
            let share = ((required - self.cash) / total).min(1.);
            for loan in &mut self.loans {
                let amount = spendable(loan) * share;
                loan.release(amount);
                self.cash += amount;
            }
        }
    }

    pub fn snapshot(&self, id: &str, today: Date) -> Option<serde_json::Value> {
        self.loans.iter().find(|l| l.id == id).map(|l| l.snapshot(today))
    }

    pub fn debt(&self) -> f64 {
        self.loans.iter().map(|l| l.balance + l.accrued).sum()
    }

    pub fn available(&self, today: Date) -> f64 {
        self.loans.iter().map(|l| l.available(today)).sum()
    }

    fn worth(&self, free: f64) -> f64 {
        self.cash + free + self.loans.iter().map(|l| l.collateral()).sum::<f64>() - self.debt()
    }

    // Settle all lines together, after applying the same price move to every holding.
    fn settle(&mut self, month: usize, free: &mut f64, result: &mut Projection) -> bool {
        let calls: f64 = self.loans.iter().map(Loan::gap).sum();
        self.withdraw_cash(calls);
        let expense = (-self.cash).max(0.);
        if expense == 0. && calls == 0. {
            return true;
        }

        let mut sold = (calls - self.cash).max(0.).min(*free);
        *free -= sold;
        self.cash += sold;
        // Sell excess collateral proportionally before touching any required cover.
        let spare: f64 = self.loans.iter().map(Loan::spare).sum();
        let released = (calls - self.cash).max(0.).min(spare);
        if released > 0. {
            for loan in &mut self.loans {
                sold += loan.release(loan.spare() * (released / spare));
            }
            self.cash += released;
        }

        // Even liquidating an underwater line in full requires outside cash.
        // If needed, use the other lines' net equity. The resulting LTV calls
        // below pay down the corresponding principal from the remaining holdings.
        let outside: f64 = self.loans.iter().map(Loan::underwater).sum();
        let need = (outside - self.cash).max(0.);
        if need > 0. {
            let equity: f64 = self.loans.iter().map(|l| (l.collateral() - l.balance).max(0.)).sum();
            let extra = need.min(equity);
            if extra > 0. {
                for loan in &mut self.loans {
                    sold += loan.release((loan.collateral() - loan.balance).max(0.) * (extra / equity));
                }
                self.cash += extra;
            }
        }
        result.forced_sales += (sold - expense).max(0.);
        // Reserve the unavoidable external payments first. Split any remaining
        // cash in proportion to each line's gap that could also be met by sales.
        let share = if calls > outside { ((self.cash - outside) / (calls - outside)).clamp(0., 1.) } else { 0. };
        let mut covered = self.cash >= -tolerance(expense);
        let first = result.first_call.is_none();
        for loan in &mut self.loans {
            let gap = loan.gap();
            if gap == 0. {
                continue;
            }
            result.calls += 1;
            if first && result.first_call.as_ref().is_none_or(|c| gap > c.repayment) {
                result.first_call = Some(Call { month, name: loan.name.clone(), ltv: loan.ltv(), repayment: gap });
            }
            let required = loan.underwater();
            let paid = (required + (gap - required) * share).min(self.cash.max(0.));
            self.cash -= paid;
            loan.balance -= paid;
            // Selling x of pledged assets also reduces capacity by maxLTV * x.
            let sale = (loan.gap() / (1. - loan.terms.max_ltv / 100.)).min(loan.collateral());
            result.forced_sales += loan.release(sale);
            loan.balance -= sale;
            covered &= loan.gap() == 0.;
        }
        covered
    }

    pub fn project(mut self, plan: &Plan, dates: &[Date], flows: &[MonthFlow], scenario: bool) -> Projection {
        let mut free: f64 = self.investments.values().sum();
        let mut result = Projection::default();
        result.points.push(self.worth(free));
        let spending = if scenario { plan.spending / 100. } else { 1. };
        let growth = (1. + plan.growth / 100.).powf(1. / 12.);
        let shift = if scenario { plan.rate_shift } else { 0. };
        let funding = self.loans.iter().position(|l| scenario && l.lombard() && l.id == plan.funding);
        for (i, flow) in flows.iter().enumerate() {
            let month = i + 1;
            let crash = scenario && plan.shock > 0. && month == plan.shock_month.clamp(1, flows.len());
            if i == 0 || crash {
                let factor = if crash { 1. - plan.shock / 100. } else { 1. };
                free *= factor;
                for loan in &mut self.loans {
                    loan.pledged_stocks *= factor;
                }
                if !self.settle(month, &mut free, &mut result) {
                    result.shortfall = Some(month);
                    // Scheduled service is also used for next month's dashboard,
                    // even if an opening margin call stops the forecast.
                    if i == 0 {
                        for loan in &self.loans {
                            result.service += loan.clone().service(
                                1,
                                dates[1],
                                shift,
                                loan.terms.capitalise,
                                &mut Projection::default(),
                            );
                        }
                    }
                    break;
                }
            }
            let inflation = (1. + plan.inflation / 100.).powf(i as f64 / 12.);
            self.cash += flow.income - flow.once - flow.expense * inflation * spending;
            if let Some(index) = funding {
                if plan.draw == 0. {
                    self.withdraw_cash(0.);
                }
                let loan = &mut self.loans[index];
                let request = if plan.draw > 0. { plan.draw * loan.fx } else { (-self.cash).max(0.) };
                let draw = request.min(loan.available(dates[i]));
                if request > draw + tolerance(request) {
                    result.limited.get_or_insert(month);
                }
                self.cash += draw;
                loan.balance += draw;
                result.drawn += draw;
            }
            free *= growth;
            for (j, loan) in self.loans.iter_mut().enumerate() {
                loan.pledged_stocks *= growth;
                let capitalise = if Some(j) == funding {
                    plan.capitalise.unwrap_or(loan.terms.capitalise)
                } else {
                    loan.terms.capitalise
                };
                let payment = loan.service(month, dates[month], shift, capitalise, &mut result);
                if i == 0 {
                    result.service += payment;
                }
                self.cash -= payment;
            }
            if !self.settle(month, &mut free, &mut result) {
                result.shortfall = Some(month);
                break;
            }
            result.points.push(self.worth(free));
        }
        result.debt = self.debt();
        result.available = self.available(dates[result.shortfall.unwrap_or(flows.len())]);
        result.ltv = funding.and_then(|i| self.loans[i].ltv());
        result
    }
}
