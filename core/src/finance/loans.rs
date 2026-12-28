//! Monthly cash flows, investment returns and loan service in the reporting currency.
use super::{date, refused, Date, MonthFlow, Plan, Result};
use serde::{Deserialize, Serialize};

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
    pub cash: f64,
    pub investments: f64,
    // Remaining original deposits and their monthly rates. New income has no
    // assigned account and earns no credit interest.
    deposits: Vec<(f64, f64)>,
    pub loans: Vec<Loan>,
}

#[derive(Clone)]
pub(super) struct Loan {
    id: String,
    terms: Terms,
    balance: f64,
    on_account: bool,
    accrued: f64,
    maturity: Option<Date>,
    fx: f64,
}

impl Loan {
    pub fn new(id: &str, terms: &Terms, balance: f64, fx: f64, on_account: bool) -> Result<Self> {
        let maturity = if terms.maturity.is_empty() { None } else { Some(date(&terms.maturity)?) };
        Ok(Self { id: id.into(), terms: terms.clone(), balance, on_account, fx, maturity, accrued: terms.accrued * fx })
    }

    // Interest accrues monthly. Only interest posted at a payment date compounds.
    fn service(&mut self, month: usize, end: Date, rate: f64, capitalise: bool, result: &mut Projection) -> f64 {
        let interest = self.balance * rate / 1200.;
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
            let posted = std::mem::take(&mut self.accrued);
            if capitalise && self.balance > 0. {
                result.capitalised += posted;
                self.balance += posted;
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
    pub service: f64,
}

impl Portfolio {
    pub fn deposit(&mut self, amount: f64, rate: f64) {
        self.cash += amount;
        if rate > 0. && amount > 0. {
            self.deposits.push((amount, rate / 1200.));
        }
    }

    pub fn debt(&self) -> f64 {
        self.loans.iter().map(|l| l.balance + l.accrued).sum()
    }

    fn worth(&self) -> f64 {
        self.cash + self.investments - self.debt()
    }

    pub fn project(mut self, plan: &Plan, dates: &[Date], flows: &[MonthFlow], scenario: bool) -> Projection {
        let mut result = Projection::default();
        result.points.push(self.worth());
        let spending = if scenario { plan.spending / 100. } else { 1. };
        let growth = (1. + plan.growth / 100.).powf(1. / 12.);
        let funding = self.loans.iter().position(|l| scenario && l.terms.lombard() && l.id == plan.funding);
        for (i, flow) in flows.iter().enumerate() {
            let month = i + 1;
            let crash = scenario && plan.shock > 0. && month == plan.shock_month.clamp(1, flows.len());
            if crash {
                self.investments *= 1. - plan.shock / 100.;
            }
            for (deposit, rate) in &mut self.deposits {
                let interest = *deposit * *rate;
                self.cash += interest;
                *deposit += interest;
            }
            let opening = self.cash;
            let inflation = (1. + plan.inflation / 100.).powf(i as f64 / 12.);
            self.cash += flow.income - flow.once - flow.expense * inflation * spending;
            if let Some(index) = funding {
                let loan = &mut self.loans[index];
                if loan.maturity.is_none_or(|d| d > dates[i]) {
                    let draw = if plan.draw > 0. { plan.draw * loan.fx } else { (-self.cash).max(0.) };
                    self.cash += draw;
                    loan.balance += draw;
                    result.drawn += draw;
                }
            }
            self.investments *= growth;
            for (j, loan) in self.loans.iter_mut().enumerate() {
                let capitalise = if loan.on_account {
                    true
                } else if Some(j) == funding {
                    plan.capitalise.unwrap_or(loan.terms.capitalise)
                } else {
                    loan.terms.capitalise
                };
                let rate = if scenario {
                    plan.loan_rates.get(&loan.id).copied().unwrap_or(loan.terms.rate)
                } else {
                    loan.terms.rate
                };
                let payment = loan.service(month, dates[month], rate, capitalise, &mut result);
                if i == 0 {
                    result.service += payment;
                }
                self.cash -= payment;
            }
            // Net withdrawals reduce the interest-bearing cash proportionally.
            if opening > 0. && self.cash < opening {
                for (deposit, _) in &mut self.deposits {
                    *deposit *= self.cash.max(0.) / opening;
                }
            }
            if self.cash < 0. {
                let needed = -self.cash;
                if needed > self.investments + tolerance(needed) {
                    result.shortfall = Some(month);
                    break;
                }
                self.investments = (self.investments - needed).max(0.);
                self.cash = 0.;
            }
            result.points.push(self.worth());
        }
        result.debt = self.debt();
        result
    }
}
