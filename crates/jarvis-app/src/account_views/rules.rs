//! What the page needs from the part that chooses an account. The rules themselves live there.
//! `JarvisApp::account_rules` is `None` until it is connected, and the controls stay hidden.
use anyhow::Result;
use jarvis_core::{model::Provider, store::Store};
use std::collections::HashMap;

pub trait AccountRules {
    fn view(&self, store: &Store) -> View;
    /// `true`: what expires first. `false`: the owner's order in `account_choice`.
    fn set_automatic(&self, store: &Store, on: bool) -> Result<()>;
    fn set_permission(&self, store: &Store, service: &str, permission: Permission) -> Result<()>;
    /// Dollars per month. `None` removes the limit.
    fn set_limit(&self, store: &Store, service: &str, dollars: Option<f64>) -> Result<()>;
    fn remove(&self, store: &Store, rule: &str) -> Result<()>;
}

#[derive(Clone, Default)]
pub struct View {
    pub automatic: bool,
    pub services: Vec<Service>,
    /// Limits for one project, thread or task.
    pub rules: Vec<Rule>,
    /// The accounts in the order they will be used, best first. Give every provider.
    pub order: HashMap<Provider, Vec<Place>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Automatic,
    WhenAsked,
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Billing {
    Subscription,
    /// Uses up a balance the owner has already paid for.
    Prepaid,
    /// Every use is added to a bill.
    Afterwards,
}

#[derive(Clone)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub permission: Permission,
    pub billing: Billing,
    /// For services that cost money per use, such as DeepSeek.
    pub money: Option<Money>,
}

/// Dollars. `None` means that the number is not known and is shown that way.
#[derive(Clone, Default)]
pub struct Money {
    pub balance: Option<f64>,
    pub today: Option<f64>,
    pub month: Option<f64>,
    pub limit: Option<f64>,
    /// Chats, teams or kinds of work it is used for.
    pub used_for: Vec<String>,
}

#[derive(Clone)]
pub struct Rule {
    pub id: String,
    /// The project, thread or task it applies to.
    pub place: String,
    /// Names of the services that may be used there.
    pub services: Vec<String>,
}

#[derive(Clone)]
pub struct Place {
    /// `None` is the usual sign-in.
    pub account: Option<String>,
    /// Only for something other than "resets first". The page words that itself from the reading
    /// it draws, so the sentence and the bars cannot disagree.
    pub reason: Option<String>,
}
