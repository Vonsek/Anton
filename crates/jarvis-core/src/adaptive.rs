//! Review feedback for the opt-in DeepSeek Go developer.
use crate::model::{now_ms, Provider, Task, TaskStatus};
use crate::store::Store;
use anyhow::Result;
use rusqlite::params;

const SERVICE: &str = "coding_review_provider_v1";

pub const SERVICES: [Provider;3] = [Provider::Antigravity,Provider::Claude,Provider::Codex];

pub fn label(p: Provider) -> &'static str {
    match p {
        Provider::Antigravity => "Antigravity Neon",
        Provider::Claude => "Claude",
        Provider::Codex => "Codex",
        Provider::OpenCode => "OpenCode",
    }
}

pub fn default_service(s: &Store) -> Provider {
    match s.get_meta(SERVICE).as_deref() {
        Some("claude") => Provider::Claude,
        Some("codex") => Provider::Codex,
        _ => Provider::Antigravity,
    }
}

pub fn ceiling(p: Provider) -> (&'static str, crate::model::Effort) {
    if p == Provider::Codex {
        ("gpt-6.3-astra", crate::model::Effort::XHigh)
    } else if p == Provider::Claude {
        ("claude-fable-5-2", crate::model::Effort::High)
    } else {
        ("gemini-4-neon-xhigh", crate::model::Effort::XHigh)
    }
}

pub fn set_default_service(s: &Store, p: Provider) -> Result<()> {
    anyhow::ensure!(SERVICES.contains(&p),"Välj Neon, Claude eller Codex.");
    s.set_meta(SERVICE,p.as_str())
}

pub fn managed(prompt: &str) -> bool {
    prompt.trim().starts_with(crate::templates::NEON_GATE)
}

pub fn switch(s: &Store, team: &str, p: Provider) -> Result<()> {
    anyhow::ensure!(SERVICES.contains(&p),"Välj Neon, Claude eller Codex.");
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    let lead = s.lead(team)?;
    anyhow::ensure!(managed(&lead.prompt),"Teamet använder inte Flash-mallen.");
    let reviewer = s.member_by_name(team,"reviewer")?.ok_or_else(|| anyhow::anyhow!("Granskare saknas."))?;
    let busy: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM org_runs WHERE team_id=?1 AND status='running')
        OR EXISTS(SELECT 1 FROM runtime r JOIN members m ON m.id=r.member_id WHERE m.team_id=?1 AND r.pid IS NOT NULL)",
        [team],|r| r.get(0))?;
    anyhow::ensure!(!busy,"Stoppa teamet och vänta tills agenterna är klara.");
    if lead.provider == p && reviewer.provider == p {return Ok(());}
    for mut member in [lead, reviewer] {
        member.provider = p;
        member.account_id = None;
        let (model,effort) = ceiling(p);
        member.model = model.into();
        member.effort = effort;
        s.update_member(&member)?;
        tx.execute("UPDATE runtime SET session_id=NULL,last_error=NULL,activity='',status='idle' WHERE member_id=?1",[member.id])?;
    }
    // The old service's report must not count as approval by the new reviewer.
    for t in s.tasks(team)?.iter().filter(|t| t.status == TaskStatus::Review) {
        s.add_comment(&t.id,"[review]","Ny granskning krävs efter tjänstebyte.")?;
        crate::review_proof::reviewer_changed(s, t)?;
        let reviewer = s.member_by_name(team,"reviewer")?.ok_or_else(|| anyhow::anyhow!("Granskare saknas."))?;
        let id = crate::model::new_id();
        tx.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,'lead','reviewer',?3,?4)",
            params![id, team, format!("Review #{} after service switch. Inspect the diff and run tests.",t.number),now_ms()])?;
        tx.execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",params![id,reviewer.id])?;
    }
    tx.commit()?;
    Ok(())
}

#[test]
fn service_selection_changes_both_roles_but_preserves_flash() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("test.db")).unwrap();
    assert_eq!(default_service(&store),Provider::Antigravity);
    set_default_service(&store,Provider::Claude).unwrap();
    assert_eq!(default_service(&store),Provider::Claude);
    assert!(set_default_service(&store,Provider::OpenCode).is_err());
    crate::delegation::delegate(&mut store, "test", "code", Some(&["developer".into()])).unwrap();
    let team = store.team_by_name("test").unwrap().unwrap().id;
    let member = |name| store.member_by_name(&team,name).unwrap().unwrap();
    let lead = member("lead");
    let reviewer = member("reviewer");
    assert_eq!(lead.provider,Provider::Claude);
    assert_eq!(reviewer.provider,Provider::Claude);
    store.update_runtime(&lead.id,|r| r.session_id = Some("old".into())).unwrap();
    store.update_runtime(&reviewer.id,|r| r.pid = Some(999)).unwrap();
    assert!(switch(&store,&team,Provider::Antigravity).is_err());
    assert_eq!(member("lead").provider,Provider::Claude);
    store.update_runtime(&reviewer.id,|r| r.pid = None).unwrap();
    switch(&store,&team,Provider::Antigravity).unwrap();
    assert_eq!(member("lead").provider,Provider::Antigravity);
    assert_eq!(member("reviewer").provider,Provider::Antigravity);
    assert_eq!(member("developer").model,FLASH);
    assert!(store.runtime(&lead.id).session_id.is_none());
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(),1);
    set_default_service(&store,Provider::Codex).unwrap();
    assert_eq!(default_service(&store),Provider::Codex);
    switch(&store,&team,Provider::Codex).unwrap();
    assert_eq!(member("lead").provider,Provider::Codex);
    assert_eq!(member("reviewer").provider,Provider::Codex);
    assert_eq!(member("developer").model,FLASH);
    assert_eq!(History::default().choose(Provider::Codex,crate::router::Tier::T4,0,true),
        ("gpt-6.3-astra",crate::model::Effort::XHigh));
    assert_eq!(History::default().choose(Provider::Claude,crate::router::Tier::T4,0,true),
        ("claude-fable-5-2",crate::model::Effort::High));
    assert_eq!(History::default().choose(Provider::Antigravity,crate::router::Tier::T4,0,true),
        ("gemini-4-neon-xhigh",crate::model::Effort::XHigh));
}

pub const FLASH: &str = "opencode-go/deepseek-v4.1-flash";
pub const PRO: &str = "opencode-go/deepseek-v4-pro";

#[derive(Clone, Debug, Default)]
pub struct Score {
    pub approved: u32,
    pub rejected: u32,
    pub tokens: i64,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub flash: Score,
    pub pro: Score,
}

#[test]
fn adaptive_dispatch_preserves_cost_controls() {
    let scores = History { flash: Score { approved: 2, rejected: 3, tokens: 0 }, ..History::default() };
    use crate::{model::Effort, router::Tier};
    assert_eq!(History::default().neon(Tier::T2,0,true), ("gemini-4-neon-medium",Effort::Medium));
    assert_eq!(scores.neon(Tier::T2,0,true), ("gemini-4-neon-high",Effort::High));
    assert_eq!(scores.neon(Tier::T4,0,true), ("gemini-4-neon-xhigh",Effort::XHigh));
    assert_eq!(scores.neon(Tier::T2,3,true), ("gemini-4-neon-xhigh",Effort::XHigh));
    assert_eq!(scores.neon(Tier::T4,3,false), ("gemini-4-neon-medium",Effort::Medium));
}

impl History {
    pub fn choose(&self, p: Provider, tier: crate::router::Tier, returns: i64, full: bool) -> (&'static str, crate::model::Effort) {
        use crate::model::Effort;
        let (model, effort) = self.neon(tier,returns,full);
        if p == Provider::Codex { return ("gpt-6.3-astra", effort); }
        if p != Provider::Claude { return (model,effort); }
        match effort {
            Effort::XHigh => ceiling(p),
            Effort::High => ("opus",Effort::High),
            _ => ("sonnet",Effort::Medium),
        }
    }

    pub fn neon(&self, tier: crate::router::Tier, returns: i64, allowed: bool) -> (&'static str, crate::model::Effort) {
        use crate::{model::Effort, router::Tier};
        if allowed && (tier >= Tier::T4 || returns >= 3) {
            ("gemini-4-neon-xhigh", Effort::XHigh)
        } else if allowed && (tier >= Tier::T3 || returns > 0 || self.promote()) {
            ("gemini-4-neon-high", Effort::High)
        } else {
            ("gemini-4-neon-medium", Effort::Medium)
        }
    }

    pub fn promote(&self) -> bool {
        let f = &self.flash;
        f.approved + f.rejected >= 5 && f.rejected > f.approved
    }
}

#[test]
fn adaptive_cost_range_excludes_direct_use_and_non_go_models() {
    let s = Store::open_in_memory().unwrap();
    for model in [FLASH, "deepseek/deepseek-flash", "opencode-go/other"] {
        s.record_turn_usage("team","dev","opencode","balanced",2,model,"default",1_000_000,1_000_000).unwrap();
    }
    let estimate = comparison(&s, 0).unwrap();
    assert_eq!(estimate.tokens, 2_000_000);
    assert!((estimate.min - 0.603).abs() < 0.00001);
    assert!((estimate.max - 1.5).abs() < 0.00001);
    assert_eq!(comparison(&s, i64::MAX).unwrap().tokens, 0);
}

#[derive(Clone, Debug, Default)]
pub struct Comparison {
    pub tokens: i64,
    pub min: f64,
    pub max: f64,
}

// DeepSeek public USD per million, Dec 2026. Bounds use all cached/off-peak
// and all uncached/peak because the local ledger has no cache breakdown.
pub fn comparison(s: &Store, since: i64) -> Result<Comparison> {
    let mut total = Comparison::default();
    let mut query = s.conn().prepare(
        "SELECT model,SUM(MAX(input_tokens,0)),SUM(MAX(output_tokens,0)) FROM turn_usage
         WHERE provider='opencode' AND model IN (?1,?2) AND created_at>=?3 GROUP BY model")?;
    let mut rows = query.query(params![FLASH, PRO, since])?;
    while let Some(row) = rows.next()? {
        let (hit, miss, output) = if row.get::<_, String>(0)? == FLASH {
            (0.003, 0.15, 0.60)
        } else {
            (0.022, 0.66, 1.98)
        };
        let input = row.get::<_, i64>(1)?;
        let out = row.get::<_, i64>(2)?;
        total.tokens += input + out;
        total.min += (hit * input as f64 + output * out as f64) / 1e6;
        total.max += 2.0 * (miss * input as f64 + output * out as f64) / 1e6;
    }
    Ok(total)
}

#[derive(Clone, Debug)]
pub struct Report {
    pub service: String,
    pub team: String,
    pub category: String,
    pub history: History,
}

pub fn dashboard(s: &Store) -> Result<(Comparison, Vec<Report>)> {
    let since = now_ms() - 30 * 86_400_000;
    let mut stmt = s.conn().prepare(
        "SELECT t.id,t.name,g.category,COALESCE(g.service,'') FROM go_reviews g JOIN teams t ON t.id=g.team_id
         WHERE g.approved IS NOT NULL AND g.submitted>=?1
         GROUP BY t.id,g.category,g.service ORDER BY MAX(g.id) DESC")?;
    let mut rows = stmt.query([since])?;
    let mut reports = Vec::new();
    while let Some(row) = rows.next()? {
        let category = row.get::<_, String>(2)?;
        let service = row.get::<_,String>(3)?;
        let history = by_category(s, &row.get::<_, String>(0)?, &category, Some(&service))?;
        let service = Provider::parse(&service).map(label).unwrap_or("Tidigare granskare").to_owned();
        if history.flash.approved + history.flash.rejected + history.pro.approved + history.pro.rejected > 0 {
            reports.push(Report { team: row.get(1)?, category, service, history });
        }
    }
    Ok((comparison(s, since)?, reports))
}

/// Normalize old settings without crossing the user's billing provider.
pub fn flash_only(model: &str) -> Result<&str> {
    let m = model.trim();
    let lower = m.to_ascii_lowercase();
    if !lower.contains("deepseek") { return Ok(m); }
    match lower.as_str() {
        "opencode/deepseek-v4.1-flash-free" => Ok("opencode/deepseek-v4.1-flash-free"),
        _ if lower.starts_with("opencode-go/deepseek") => Ok(FLASH),
        _ if lower.starts_with("deepseek/") => Ok("deepseek/deepseek-flash"),
        _ if lower.contains("flash") && !lower.contains("pro") => Ok(m),
        _ => anyhow::bail!("Endast DeepSeek Flash är tillåtet. Välj ett Flash-ID för denna leverantör."),
    }
}

/// Enforce the same model family for live, resumed and quick turns, even
/// when a saved team or a legacy route carries another Antigravity slug.
pub fn neon_id(model: &str, effort: crate::model::Effort) -> &'static str {
    use crate::model::Effort;
    match effort {
        Effort::Default => match model.rsplit('-').next() {
            Some("low") => "gemini-4-neon-low",
            Some("xhigh" | "max") => "gemini-4-neon-xhigh",
            Some("high") => "gemini-4-neon-high",
            _ => "gemini-4-neon-medium",
        },
        Effort::Low => "gemini-4-neon-low",
        Effort::Medium => "gemini-4-neon-medium",
        Effort::High => "gemini-4-neon-high",
        Effort::Max | Effort::XHigh => "gemini-4-neon-xhigh",
    }
}

pub fn returns(store: &Store, id: &str) -> Result<i64> {
    Ok(store.conn().query_row("SELECT COUNT(*) FROM go_reviews WHERE task_id=?1 AND approved=0",
        [id], |r| r.get(0))?)
}

pub fn category(title: &str) -> &'static str {
    let title = title.to_lowercase();
    for (name, keys) in [
        ("Gränssnitt", &["design", "layout", "knapp", "egui", "css", "visual"][..]),
        ("Felsökning", &["panic", "bug", "krasch", "crash", "fix", "fel"][..]),
        ("Tester", &["test", "verifier", "regression"][..]),
        ("Dokumentation", &["readme", "docs", "dokument"][..]),
    ] {
        if keys.iter().any(|key| title.contains(key)) { return name; }
    }
    "Utveckling"
}

// Called in the same transaction as the agent's status transition. A run
// isn't used until both the process outcome and the reviewer verdict exist.
pub(crate) fn observe(store: &Store, next: &Task, actor: &str) -> Result<()> {
    let old = store.task(&next.id)?;
    let changed = next.title.trim() != old.title || next.description != old.description;
    if old.status == next.status && !changed { return Ok(()); }
    if old.status != TaskStatus::Review && next.status != TaskStatus::Review { return Ok(()); }
    let db = store.conn();
    let gated = store.lead(&old.team_id)?.prompt.trim().starts_with(crate::templates::NEON_GATE);
    if old.status == TaskStatus::Review {
        let independent = gated && !changed && actor == "reviewer"
            && store.member_by_name(&old.team_id, actor)?.is_some_and(|r| SERVICES.contains(&r.provider) && !r.is_lead);
        if independent {
            db.execute("UPDATE go_reviews SET approved=?1,service=(SELECT provider FROM members
                WHERE team_id=?3 AND name=?4) WHERE task_id=?2 AND approved IS NULL",
                params![next.status == TaskStatus::Done, old.id,old.team_id,actor])?;
        } else {
            db.execute("DELETE FROM go_reviews WHERE task_id=?1 AND approved IS NULL", [&old.id])?;
        }
    }
    if gated && actor == "developer" && next.status == TaskStatus::Review {
        db.execute("DELETE FROM go_reviews WHERE task_id=?1 AND approved IS NULL", [&old.id])?;
        db.execute("INSERT INTO go_reviews(task_id,team_id,category,run_id,submitted)
            SELECT ?1,?2,?3,id,?4 FROM org_runs WHERE team_id=?2 AND member=?5
            AND provider='opencode' AND status='running' AND (task_id IS NULL OR task_id=?1)",
            params![old.id, old.team_id, category(&next.title), now_ms(), actor])?;
    }
    Ok(())
}

pub fn history(store: &Store, team: &str, title: &str) -> Result<History> {
    by_category(store, team, category(title), None)
}

fn by_category(store: &Store, team: &str, kind: &str, service: Option<&str>) -> Result<History> {
    let mut scores = History::default();
    let mut query = store.conn().prepare(
        "SELECT u.model,g.approved,u.input_tokens+u.output_tokens FROM go_reviews g
         JOIN org_runs r ON r.id=g.run_id AND r.status='completed'
         JOIN turn_usage u ON u.run_id=r.id AND u.provider='opencode'
         WHERE g.team_id=?1 AND g.category=?2 AND g.approved IS NOT NULL AND g.submitted>=?3
         AND (?6 IS NULL OR COALESCE(g.service,'')=?6)
         AND u.model IN (?4,?5) ORDER BY g.id DESC LIMIT 10")?;
    let mut rows = query.query(params![team, kind, now_ms()-30*86_400_000, FLASH, PRO,service])?;
    while let Some(row) = rows.next()? {
        let score = if row.get::<_, String>(0)? == FLASH { &mut scores.flash } else { &mut scores.pro };
        if row.get::<_, bool>(1)? { score.approved += 1; } else { score.rejected += 1; }
        score.tokens += row.get::<_, i64>(2)?;
    }
    Ok(scores)
}
