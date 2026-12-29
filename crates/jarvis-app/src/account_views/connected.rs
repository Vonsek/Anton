//! Connects the Subscriptions page to the part that chooses services and accounts.
use super::rules::{AccountRules, Billing, Money, Permission, Place, Rule, Service as Row, View};
use anyhow::{anyhow, ensure, Result};
use jarvis_core::credits;
use jarvis_core::model::Provider;
use jarvis_core::service_rules::{self, Mode, Rules, Scope, Service};
use jarvis_core::store::Store;
use jarvis_core::supervisor::{accounts, Supervisor};

pub struct Connected(pub Supervisor);

fn service(id: &str) -> Result<Service> {
    Service::ALL.into_iter().find(|s| s.id() == id).ok_or_else(|| anyhow!("Unknown service: {id}"))
}

fn name(s: Service) -> String {
    match s {
        Service::DeepseekCredits => crate::language::tr("DeepSeek-saldo").to_owned(),
        Service::OtherApi => crate::language::tr("Andra API-nycklar").to_owned(),
        other => other.label().to_owned(),
    }
}

fn billing(s: &Store, service: Service) -> Billing {
    match service {
        Service::DeepseekCredits => Billing::Prepaid,
        Service::OtherApi => Billing::Afterwards,
        Service::Claude if !accounts::is_subscription(s, Provider::Claude) => Billing::Afterwards,
        Service::Codex if !accounts::is_subscription(s, Provider::Codex) => Billing::Afterwards,
        _ => Billing::Subscription,
    }
}

fn place(s: &Store, scope: &Scope) -> String {
    match scope {
        Scope::All => String::new(),
        Scope::Project(path) => s.teams().unwrap_or_default().into_iter()
            .find(|t| scope.same(&Scope::Project(t.project_path.clone()))).map(|t| t.name)
            .unwrap_or_else(|| path.rsplit('\\').next().unwrap_or(path).to_owned()),
        Scope::Thread(id) => s.team(id)
            .map_or_else(|_| id.clone(), |t| jarvis_core::assistant::chat_name(s, &t).to_owned()),
        Scope::Task(id) => s.task(id).map_or_else(|_| id.clone(), |t| format!("#{} {}", t.number, t.title)),
    }
}

impl AccountRules for Connected {
    fn view(&self, s: &Store) -> View {
        let rules = Rules::load(s);
        let services = Service::ALL.into_iter().map(|service| Row {
            id: service.id().into(),
            name: name(service),
            permission: match rules.verdict(&[Scope::All], service).mode {
                Mode::Automatic => Permission::Automatic,
                Mode::OnRequest => Permission::WhenAsked,
                Mode::Never => Permission::Never,
            },
            billing: billing(s, service),
            money: (service == Service::DeepseekCredits).then(|| Money {
                balance: credits::left(s),
                // Dollars are stored per month.
                today: None,
                month: Some(credits::spent(s)),
                limit: credits::limit(s),
                used_for: credits::used_for(s),
            }),
        }).collect();
        let narrow = rules.scopes().into_iter().filter(|scope| *scope != Scope::All).map(|scope| {
            let levels = [scope.clone(), Scope::All];
            let first = rules.preferred(&levels[..1]);
            let allowed = Service::ALL.into_iter()
                .filter(|x| first.map_or_else(|| rules.verdict(&levels, *x).mode == Mode::Automatic, |only| only == *x));
            Rule { id: scope.key(), place: place(s, &scope), services: allowed.map(name).collect() }
        }).collect();
        let order = Provider::ALL.into_iter().map(|p| {
            let places = self.0.account_order(s, p).unwrap_or_else(|e| {
                eprintln!("Account order: {e:#}");
                Vec::new()
            });
            (p, places.into_iter().map(|(account, reason)| Place { account, reason }).collect())
        }).collect();
        View { automatic: accounts::automatic(s), services, rules: narrow, order }
    }

    fn set_automatic(&self, s: &Store, on: bool) -> Result<()> {
        s.try_interactive_write(|| accounts::set_automatic(s, on))
    }

    fn set_permission(&self, s: &Store, id: &str, permission: Permission) -> Result<()> {
        let mode = match permission {
            Permission::Automatic => Mode::Automatic,
            Permission::WhenAsked => Mode::OnRequest,
            Permission::Never => Mode::Never,
        };
        let service = service(id)?;
        s.try_interactive_write(|| service_rules::set_mode(s, &Scope::All, service, Some(mode)))
    }

    fn set_limit(&self, s: &Store, id: &str, dollars: Option<f64>) -> Result<()> {
        ensure!(service(id)? == Service::DeepseekCredits, "This service has no limit of its own");
        s.try_interactive_write(|| credits::set_limit(s, dollars))
    }

    fn remove(&self, s: &Store, rule: &str) -> Result<()> {
        s.try_interactive_write(|| service_rules::remove(s, rule))
    }
}
