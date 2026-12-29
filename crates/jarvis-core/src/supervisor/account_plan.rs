//! Which account of one service takes the next turn. Pure: the caller supplies the readings and
//! the time, so a whole week can be tested without waiting for it.
//!
//! The account whose week ends first is used first, because what is left there is lost at the
//! reset. A short window only decides whether that account can take one more turn right now.

/// Used until an account has measured turns of its own.
const SHORT_COST: f64 = 15.0;
const LONG_COST: f64 = 3.0;
/// Older readings can miss work done elsewhere, so fresh ones go first.
const OLD_MS: i64 = 12 * 3_600_000;
/// Services report the same reset a few seconds apart.
const SAME_RESET_MS: i64 = 10 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Span {
    Short,
    Week,
    Month,
    /// A weekly limit for the model of this turn.
    Model,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub span: Span,
    /// Percent left.
    pub left: f64,
    /// None after the reset has passed: the window is open and its next reset is not known yet.
    pub reset: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Open,
    Full(i64),
    SignedOut,
    Paused,
}

#[derive(Debug, Clone)]
pub struct View {
    pub account: Option<String>,
    pub state: State,
    pub windows: Vec<Window>,
    pub age_ms: i64,
    /// Turns on this account that have not finished.
    pub running: usize,
    /// Measured percent per turn, when there are enough turns to tell.
    pub short_cost: Option<f64>,
    pub long_cost: Option<f64>,
}

impl View {
    fn cost(&self, w: &Window) -> f64 {
        let measured = if w.span == Span::Short { self.short_cost } else { self.long_cost };
        measured.unwrap_or(if w.span == Span::Short { SHORT_COST } else { LONG_COST })
    }

    fn measured(&self, w: &Window) -> bool {
        if w.span == Span::Short { self.short_cost.is_some() } else { self.long_cost.is_some() }
    }

    fn free(&self, w: &Window) -> f64 {
        w.left - self.running as f64 * self.cost(w)
    }

    /// One more turn is expected to finish. Without a short reading, a guess limits the crowd.
    fn fits(&self) -> bool {
        let unknown = !self.windows.iter().any(|w| w.span == Span::Short)
            && (self.running + 1) as f64 * self.short_cost.unwrap_or(SHORT_COST) > 100.0;
        !unknown && self.windows.iter().all(|w| self.free(w) >= self.cost(w))
    }

    /// One more turn is reasonable when nothing better exists. Only measured use can refuse it,
    /// and never what the owner asks while something is left: running jobs can take hours.
    fn starts(&self, asked: bool) -> bool {
        self.windows.iter().all(|w| self.free(w) > 0.0 || !self.measured(w) || ((asked || self.running == 0) && w.left > 0.0))
    }

    /// Measured turns show that the next one would end in the middle.
    fn ends_midway(&self) -> bool {
        self.windows.iter().any(|w| self.measured(w) && self.free(w) < self.cost(w))
    }

    fn tightest(&self) -> f64 {
        self.windows.iter().map(|w| self.free(w)).fold(100.0 - self.running as f64 * SHORT_COST, f64::min)
    }

    /// Percent left after the running turns and `more` new ones, counting guesses as almost nothing.
    fn left_after(&self, more: f64) -> f64 {
        self.windows.iter()
            .map(|w| w.left - (self.running as f64 + more) * if self.measured(w) { self.cost(w) } else { 1.0 })
            .fold(100.0, f64::min)
    }

    fn long(&self) -> Option<&Window> {
        let of = |span| self.windows.iter().find(|w| w.span == span);
        of(Span::Week).or_else(|| of(Span::Month))
    }

    /// Lower goes first.
    fn rank(&self) -> (u8, i64, i64) {
        let bucket = |reset: i64| (reset + SAME_RESET_MS / 2) / SAME_RESET_MS;
        match self.long().and_then(|w| w.reset.filter(|_| w.left > 0.0)) {
            Some(reset) => {
                let short = self.windows.iter().find(|w| w.span == Span::Short).and_then(|w| w.reset);
                (u8::from(self.age_ms > OLD_MS), bucket(reset), short.map_or(i64::MAX, bucket))
            }
            None => (2, 0, 0),
        }
    }
}

pub struct Ask {
    /// The account the member has now, as an index in the list.
    pub current: Option<usize>,
    /// A conversation is open there, so moving costs its session.
    pub talking: bool,
    /// The owner chose the current account for this member.
    pub chosen: bool,
    /// The list is already in the owner's own order.
    pub manual: bool,
    /// Percent that this turn must leave for the main chat. Zero for the owner's own messages.
    pub reserve: f64,
    /// The owner waits for the answer to this turn.
    pub asked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    Talking,
    Chosen,
    Manual,
    /// The long window that ends first, and what is left in it.
    Expiring { reset: i64, left: f64 },
    Unknown,
    /// The account with this index comes first but cannot take more turns now.
    Overflow(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hold {
    Limit,
    /// The turns already running are expected to use what is left.
    Busy,
    Reserve,
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Use(usize, Why),
    Wait(Hold, Option<i64>),
    SignIn,
}

/// Every account, first to use first, and the one that was passed over because it is crowded.
pub fn order(views: &[View], manual: bool) -> (Vec<usize>, Option<usize>) {
    let ask = Ask { current: None, talking: false, chosen: false, manual, asked: false, reserve: 0.0 };
    let (first, crowded) = match decide(views, &ask) {
        Decision::Use(i, Why::Overflow(over)) => (Some(i), Some(over)),
        Decision::Use(i, _) => (Some(i), None),
        _ => (None, None),
    };
    let mut all: Vec<usize> = (0..views.len()).collect();
    if !manual {
        all.sort_by_key(|i| (Some(*i) != first, match views[*i].state {
            State::Open => (0, views[*i].rank()),
            State::Full(until) => (1, (0, until, 0)),
            State::SignedOut => (2, (0, 0, 0)),
            State::Paused => (3, (0, 0, 0)),
        }));
    }
    (all, crowded.filter(|_| !manual))
}

pub fn decide(views: &[View], ask: &Ask) -> Decision {
    let open: Vec<usize> = (0..views.len()).filter(|i| views[*i].state == State::Open).collect();
    // The reserve only matters on the last account that still has it.
    let kept = |i: usize| ask.reserve <= 0.0
        || views[i].left_after(1.0) >= ask.reserve
        || open.iter().any(|j| *j != i && views[*j].left_after(0.0) >= ask.reserve);
    let mut order = open.clone();
    if !ask.manual {
        order.sort_by(|a, b| views[*a].rank().cmp(&views[*b].rank())
            .then_with(|| views[*b].tightest().total_cmp(&views[*a].tightest()))
            .then_with(|| (Some(*b) == ask.current).cmp(&(Some(*a) == ask.current)))
            .then_with(|| a.cmp(b)));
    }
    let fits = order.iter().copied().find(|i| views[*i].fits() && kept(*i));
    if let Some(now) = ask.current.filter(|i| (ask.talking || ask.chosen) && open.contains(i)) {
        let better = views[now].ends_midway() && fits.is_some_and(|i| i != now);
        if !better && views[now].starts(ask.asked) && kept(now) {
            return Decision::Use(now, if ask.chosen { Why::Chosen } else { Why::Talking });
        }
    }
    let least_loaded = || order.iter().copied().filter(|i| views[*i].starts(ask.asked) && kept(*i))
        .max_by(|a, b| views[*a].tightest().total_cmp(&views[*b].tightest()));
    if let Some(i) = fits.or_else(least_loaded) {
        let first = order[0];
        let why = if i != first && (ask.manual || views[first].rank().0 < 2) {
            Why::Overflow(first)
        } else if ask.manual {
            Why::Manual
        } else {
            match views[i].long().and_then(|w| w.reset.map(|reset| (reset, w.left))) {
                Some((reset, left)) if left > 0.0 => Why::Expiring { reset, left },
                _ => Why::Unknown,
            }
        };
        return Decision::Use(i, why);
    }
    let first_reset = views.iter().filter_map(|v| if let State::Full(until) = v.state { Some(until) } else { None }).min();
    if open.iter().any(|i| !kept(*i)) {
        let saved = open.iter().filter_map(|i| {
            views[*i].windows.iter().filter(|w| w.left < ask.reserve + views[*i].cost(w)).filter_map(|w| w.reset).max()
        }).min();
        return Decision::Wait(Hold::Reserve, saved.into_iter().chain(first_reset).min());
    }
    // Running turns can only free an account that still has something left.
    if open.iter().any(|i| views[*i].running > 0 && views[*i].windows.iter().all(|w| w.left > 0.0)) {
        return Decision::Wait(Hold::Busy, None);
    }
    // The others have an empty window, such as 99.7 percent used that is not refused yet.
    let empty = open.iter().filter_map(|i| views[*i].windows.iter().filter(|w| w.left <= 0.0).filter_map(|w| w.reset).max()).min();
    match empty.into_iter().chain(first_reset).min() {
        Some(until) => Decision::Wait(Hold::Limit, Some(until)),
        None if !open.is_empty() => Decision::Wait(Hold::Limit, None),
        None if views.iter().any(|v| v.state == State::SignedOut) => Decision::SignIn,
        None => Decision::Wait(Hold::Paused, None),
    }
}

/// Learns what a turn costs in one window. Readings arrive less often than turns finish, so the
/// turns in between share the difference.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Meter {
    left: f64,
    reset: i64,
    pending: u32,
    pub samples: u32,
    cost: f64,
}

impl Meter {
    pub fn cost(&self) -> Option<f64> {
        (self.samples >= 3).then(|| self.cost.max(0.5))
    }

    /// `reading` is None when nothing new was reported since the last finished turn.
    pub fn finished(&mut self, reading: Option<(f64, i64)>) {
        self.pending += 1;
        let Some((left, reset)) = reading else { return };
        if (reset - self.reset).abs() < SAME_RESET_MS && left <= self.left {
            let each = (self.left - left) / f64::from(self.pending);
            self.cost = if self.samples == 0 { each } else { self.cost * 0.7 + each * 0.3 };
            self.samples = (self.samples + self.pending).min(1_000);
        }
        (self.left, self.reset, self.pending) = (left, reset, 0);
    }
}

#[cfg(test)]
#[path = "account_plan_tests.rs"]
mod tests;
