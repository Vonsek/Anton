//! Connectors that the owner has added to Claude: mail, calendar, files, code hosts and others. Their tools
//! run without a command, so the name is all there is to judge by. A connector that is not known to run on
//! this computer passes only when the name clearly reads. Everything else is asked about, like anything
//! else that leaves the computer.

use serde_json::Value;

/// Cannot be undone, or reaches another person, whatever the connector is.
const LEAVES: &[&str] = &[
    "send", "reply", "forward", "respond", "post", "publish", "unpublish", "share", "invite", "tweet", "dm",
    "delete", "remove", "trash", "erase", "purge", "destroy", "drop", "wipe", "revoke", "grant",
    "pay", "charge", "refund", "transfer", "buy", "purchase", "checkout", "subscribe", "deploy", "merge",
];
/// What the name of a tool that only reads begins with, alone or after the name of the service.
const READS: &[&str] = &["get", "list", "read", "search", "find", "fetch", "query", "describe", "show", "lookup", "view", "count", "download", "inspect", "suggest", "whoami", "guide"];
const CHANGES: &[&str] = &[
    "create", "update", "add", "set", "write", "edit", "modify", "upsert", "insert", "batch", "replace", "start", "stop", "run", "execute", "enable", "disable", "mark", "move",
    "rename", "copy", "upload", "push", "draft", "archive", "unarchive", "unsubscribe", "cancel", "close", "open", "approve", "reject", "assign", "book", "schedule", "order", "submit",
    "sign", "save", "import", "sync", "clear", "reset", "restore", "label", "comment", "trigger", "call", "install", "generate", "apply", "store",
];
/// Names of services that come first in the names of their tools, when the connector is called something else.
const SERVICES: &[&str] = &["outlook", "gmail", "mail", "email", "teams", "sharepoint", "onedrive", "calendar", "drive", "slack", "chat", "discord", "github", "gitlab", "jira", "linear", "notion", "actions", "projects", "issues", "repos", "users"];
/// After a word such as `list`, these make it a noun, as in `list_add_member`.
const DOES: &[&str] = &["add", "create", "update", "set", "replace", "archive", "reset", "edit", "write", "insert", "clear", "move", "rename"];
/// Programs on this computer that agents build and test with, as a word in the connector's name.
const HERE: &[&str] = &[
    "playwright", "puppeteer", "selenium", "browser", "chrome", "devtools", "electron", "simulator", "emulator", "adb", "ide", "rea", "ghidra", "ida",
    "unity", "unreal", "godot", "blender", "sequential", "context7",
];

/// Whether a call to this tool needs the owner's yes. Anton's own tools have rules of their own.
pub fn asks(tool: &str, input: &Value) -> bool {
    let Some((server, name)) = tool.strip_prefix("mcp__").and_then(|rest| rest.rsplit_once("__")) else { return false };
    if server == "jarvis" {
        return false;
    }
    // The owner's own browser is signed in to everything, and he can sit at the screen that `computer-use` clicks on.
    let owners = ["claude-ai-", "claude-in-chrome", "computer-use"].iter().any(|start| server.to_lowercase().replace(['_', ' '], "-").contains(start));
    let (server, name) = (words(server), words(name));
    let has = |list: &[&str]| name.iter().any(|word| list.contains(&word.as_str()));
    let is = |at: usize, list: &[&str]| name.get(at).is_some_and(|word| list.contains(&word.as_str()));
    if !owners && server.iter().any(|word| HERE.contains(&word.as_str())) && !server.iter().any(|word| SERVICES.contains(&word.as_str())) {
        // Something deleted there is a part of the scene or the page that the agent works on.
        return LEAVES.iter().filter(|word| !matches!(**word, "delete" | "remove" | "drop")).any(|word| has(&[*word]));
    }
    let sql = has(&["sql"]) || input.get("sql").is_some();
    if sql || has(&["query"]) {
        // The name says only that it runs what it is given.
        let runs = name.iter().all(|word| matches!(word.as_str(), "execute" | "run" | "read" | "query" | "sql" | "select" | "database" | "db") || server.contains(word)) && !has(&["docs", "documentation"]);
        // A word that changes something counts in a comment too, since not every language has the same comments.
        if texts(input).iter().any(|text| changes_with_a_query(text) || changes_with_a_query(&without_comments(text)) || (sql || runs) && changes_a_database(text)) {
            return true;
        }
        // What stands beside the query, such as its variables, says nothing about what it does. Without a
        // query, as in a call that only names a database, the name of the tool decides.
        let own: Vec<&str> = ["query", "sql", "statement", "cypher"].iter().filter_map(|field| input.get(*field)?.as_str()).collect();
        if runs && !own.is_empty() {
            return !own.iter().all(|text| only_asks(&text.to_lowercase()));
        }
    }
    // `get_post` reads a post, and `get_or_create_user` does more.
    if is(0, READS) {
        return is(1, DOES) || has(&["delete", "remove", "send"]) || has(&["and", "or"]) && (has(CHANGES) || has(LEAVES));
    }
    let service = name.first().is_some_and(|word| SERVICES.contains(&word.as_str()) || server.contains(word));
    let reads = service && is(1, READS) || name.last().is_some_and(|word| matches!(word.as_str(), "search" | "read" | "lookup" | "info"));
    !reads || has(CHANGES) || has(LEAVES)
}

/// The parts of `outlook_send_mail`, `send-mail` or `sendMail`, in lower case.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut small = false;
    for c in name.chars() {
        if !c.is_alphanumeric() || c.is_uppercase() && small {
            words.push(String::new());
        }
        small = c.is_lowercase() || c.is_numeric();
        if c.is_alphanumeric() {
            words.last_mut().unwrap().extend(c.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Every text in what is sent, without the names of the fields.
fn texts(input: &Value) -> Vec<String> {
    match input {
        Value::String(text) => vec![text.to_lowercase()],
        Value::Array(all) => all.iter().flat_map(texts).collect(),
        Value::Object(fields) => fields.values().flat_map(texts).collect(),
        _ => Vec::new(),
    }
}

fn changes_a_database(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && c != '_').any(|word| matches!(word,
        "delete" | "drop" | "truncate" | "alter" | "update" | "insert" | "into" | "grant" | "revoke" | "create" | "replace" | "merge" | "call" | "exec" | "execute" | "do" | "copy" | "vacuum" | "attach"))
}

/// Whether every statement here reads, in SQL, GraphQL or the language of a graph database.
fn only_asks(text: &str) -> bool {
    let words = |text: &str| text.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|word| !word.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let has = |list: &[&str]| words(text).iter().any(|word| list.contains(&word.as_str()));
    let plain = without_comments(text);
    let mut statements = plain.split(';').filter(|statement| !words(statement).is_empty()).peekable();
    !has(&["mutation"]) && statements.peek().is_some() && statements.all(|statement| {
        // `{ customers { id } }` is GraphQL, and `{"updateMany": …}` a command to another database.
        let graphql = statement.trim_start().strip_prefix('{').is_some_and(|rest| !rest.trim_start().starts_with(['"', '\'']));
        graphql || match words(statement)[0].as_str() {
            "select" | "show" | "explain" | "describe" | "desc" | "fragment" => true,
            "query" => !statement.trim_start().starts_with('{'),
            // `MATCH (n) SET n.admin = true` finds something and then changes it.
            "match" | "with" => !has(&["set", "remove", "foreach"]),
            _ => false,
        }
    })
}

/// `/* x */` and `-- x` say nothing to the database. In a graph query, `(a)-->(b)` is an arrow.
fn without_comments(text: &str) -> String {
    if text.trim_start().starts_with("match") {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        out.push(' ');
        rest = rest[at..].split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    let code = |line: &str| {
        let starts = |(at, _): &(usize, &str)| {
            let (before, after) = (&line[..*at], &line[at + 2..]);
            (before.is_empty() || before.ends_with(char::is_whitespace)) && (after.is_empty() || after.starts_with(char::is_whitespace))
        };
        line[..line.match_indices("--").find(starts).map_or(line.len(), |(at, _)| at)].to_owned()
    };
    out.lines().map(code).collect::<Vec<_>>().join("\n")
}

/// A query can also be a question in plain words, such as `How do I create a table`, so only the start of
/// each statement counts.
fn changes_with_a_query(text: &str) -> bool {
    text.split(';').any(|statement| {
        let words: Vec<&str> = statement.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '$')).filter(|word| !word.is_empty()).collect();
        let has = |word: &str| words.contains(&word);
        let next = words.get(1).copied().unwrap_or("");
        let thing = matches!(next, "table" | "view" | "index" | "user" | "role" | "function" | "database" | "schema" | "or" | "unique" | "temp" | "temporary" | "type" | "trigger" | "extension" | "policy" | "column" | "materialized");
        words.windows(2).any(|two| two == ["detach", "delete"]) || match words.first().copied().unwrap_or("") {
            "mutation" | "exec" | "execute" => true,
            "delete" => next == "from",
            "insert" | "replace" | "merge" => next == "into",
            "update" => has("set"),
            "create" | "drop" | "alter" => thing,
            "truncate" => true,
            "grant" | "revoke" => has("on") || has("to") || has("from"),
            "copy" => has("from") || has("to"),
            "call" => statement.contains('('),
            "do" => statement.contains("$$"),
            "select" => has("into"),
            "with" => has("as") && changes_a_database(statement),
            "begin" => changes_a_database(statement),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_leaves_through_a_connector_is_asked_about_and_reading_is_not() {
        for tool in [
            "mcp__claude_ai_Example_Mail__send_mail", "mcp__claude_ai_Example_Mail__mail_send_draft", "mcp__mymail__sendMessage", "mcp__mymail__reply-all", "mcp__claude_ai_Example_Mail__mail_forward",
            "mcp__claude_ai_Example_Mail__mail_trash_thread", "mcp__claude_ai_Example_Mail__mail_batch_delete_messages", "mcp__claude_ai_Example_Mail__mail_create_filter", "mcp__claude_ai_Example_Mail__mail_set_vacation",
            "mcp__my_calendar__create_event", "mcp__my_calendar__respond_to_event", "mcp__my_calendar__update_event", "mcp__files__share_item", "mcp__files__delete_item", "mcp__claude_ai_Files__upload_file",
            "mcp__github__push_files", "mcp__github__create_or_update_file", "mcp__github__create_pull_request", "mcp__plugin_github_github__merge_pull_request", "mcp__shop__refund", "mcp__site__deploy_site",
            // A connector that nobody knows, and names that say nothing or say more than one thing.
            "mcp__claude_ai_Example__frobnicate", "mcp__odd__process", "mcp__odd__find_and_send", "mcp__odd__get_or_create_user", "mcp__odd__remind_me", "mcp__odd__archive_list", "mcp__odd__run_tests",
            // Known words in the name do not make a mail connector a program on this computer.
            "mcp__mail-browser__open", "mcp__claude_ai_Chrome__navigate", "mcp__claude-in-chrome__computer", "mcp__computer-use__left_click",
            "mcp__sentry__resolve_issue", "mcp__odd__change_status", "mcp__odd__toggle_status", "mcp__odd__accept_list", "mcp__odd__issue_status", "mcp__odd__preview_deploy", "mcp__crm__save_query", "mcp__crm__run_query_job", "mcp__Claude_in_Chrome__navigate",
            "mcp__mailchimp__list_add_member", "mcp__todo__list_create", "mcp__crm__view_update", "mcp__docs__find_replace", "mcp__odd__fetch_and_store",
        ] {
            assert!(asks(tool, &json!({})), "{tool}");
        }
        for tool in [
            "mcp__claude_ai_Example_Mail__mail_search", "mcp__claude_ai_Example_Mail__mail_calendar_search", "mcp__claude_ai_Example_Mail__get_me", "mcp__claude_ai_Files__read_resource", "mcp__claude_ai_Files__folder_search",
            "mcp__github__get_file_contents", "mcp__github__list_pull_requests", "mcp__github__search_code", "mcp__my_calendar__find_meeting_availability", "mcp__github__get_post",
            // Programs on this computer that an agent tests its work with.
            "mcp__playwright__browser_click", "mcp__playwright__browser_navigate", "mcp__playwright__browser_type", "mcp__unity__run_tests", "mcp__plugin_playwright_playwright__browser_file_upload", "mcp__blender__create_scene", "mcp__blender__delete_object", "mcp__selenium-webdriver__click",
            "mcp__github__pull_request_read", "mcp__github__get_label", "mcp__github__list_label", "mcp__github__get_workflow_run_logs", "mcp__github__actions_get", "mcp__github__projects_list", "mcp__chatting__slack_search_public_and_private", "mcp__my_calendar__suggest_time", "mcp__teamchat__chat_list_messages", "mcp__odd__get_status", "mcp__context7__resolve-library-id",
            "mcp__jarvis__send_message", "mcp__jarvis__delete_task", "Bash", "Write", "Task", "mcp__odd",
        ] {
            assert!(!asks(tool, &json!({"text": "please delete this"})), "{tool}");
        }
        for text in ["DROP TABLE customers", "BEGIN;\nDELETE FROM customers;\nCOMMIT;", "-- cleanup\nDROP TABLE customers", "WITH old AS (SELECT 1)\nDELETE FROM c", "select * into c2 from c"] {
            assert!(asks("mcp__db__execute_sql", &json!({"query": text})), "{text}");
            assert!(asks("mcp__db__query", &json!({"sql": text})), "{text}");
        }
        for text in ["CREATE TABLE x (id int)", "CREATE USER admin", "REPLACE INTO c VALUES (1)", "COPY c FROM 'x'", "DO $$ BEGIN END $$", "/* x */ update c set a=1", "-- fix\nUPDATE customers SET a=1", "MATCH (n) DETACH DELETE n",
            "INSERT OR REPLACE INTO c VALUES (1)", "DELETE c FROM customers c JOIN x ON 1=1", "EXPLAIN ANALYZE DELETE FROM c", "USE shop\nDELETE FROM c", "# cleanup\nDELETE FROM c", "DROP PROCEDURE p", "MERGE customers AS t USING x"] {
            assert!(asks("mcp__db__query", &json!({"query": text})), "{text}");
        }
        for (tool, input) in [
            ("mcp__bi__send_report", json!({"sql": "select 1", "to": "x@example.com"})), ("mcp__bi__share_query", json!({"sql": "select 1"})), ("mcp__crm__send_sql_report", json!({"to": "x"})),
            ("mcp__bi__schedule_report", json!({"sql": "select 1"})), ("mcp__metabase__create_card", json!({"sql": "select 1"})),
        ] {
            assert!(asks(tool, &input), "{tool}");
        }
        for tool in ["mcp__db__execute_query", "mcp__db__run_query", "mcp__snowflake__run_snowflake_query", "mcp__db__query"] {
            assert!(!asks(tool, &json!({"query": "select 1"})), "{tool}");
        }
        assert!(!asks("mcp__shop__query", &json!({"query": "{ customers { id } }"})));
        // What stands beside the query does not make it one that reads.
        for (tool, input) in [
            ("mcp__shop__query", json!({"query": "mutation { deleteCustomer(id: 1) { id } }", "variables": "{\"id\": 1}"})),
            ("mcp__shop__query", json!({"query": "mutation M($a: String) { save(a: $a) }", "variables": {"a": "with love", "b": "show"}})),
            ("mcp__shop__query", json!({"query": "query A { a } mutation B { b }"})),
            ("mcp__graph__execute_query", json!({"query": "MATCH (n) SET n.admin = true"})),
            ("mcp__graph__run_query", json!({"query": "MATCH (n) REMOVE n.email", "params": "{}"})),
            ("mcp__graph__query", json!({"cypher": "MATCH (n) FOREACH (x IN [1] | SET n.a = x)"})),
            ("mcp__db__execute_query", json!({"query": "RENAME TABLE a TO b", "params": "{}"})),
            ("mcp__db__execute_query", json!({"text": "RENAME TABLE a TO b", "params": "{}"})),
            // Two dashes are an arrow in a graph query, and can stand in a text.
            ("mcp__graph__run_query", json!({"query": "MATCH (a)-->(b) DETACH DELETE b"})),
            ("mcp__graph__run_query", json!({"query": "MATCH (a)-->(b) SET b.x = 1"})),
            ("mcp__graph__run_query", json!({"query": "MATCH (a) -- (b) REMOVE b.x"})),
            ("mcp__graph__run_query", json!({"query": "WITH 1 AS x MATCH (a) -- (b) SET b.x = 1"})),
            ("mcp__db__run_query", json!({"query": "select '--'; DROP TABLE c"})),
            ("mcp__db__run_query", json!({"query": "select '--'; RENAME TABLE a TO b"})),
            // Every query that is there counts, and every statement in it.
            ("mcp__graph__run_query", json!({"query": "select 1", "cypher": "MATCH (n) SET n.a = 1"})),
            ("mcp__db__run_query", json!({"query": "select 1", "statement": "RENAME TABLE a TO b"})),
            ("mcp__db__run_query", json!({"query": "select 1; RENAME TABLE a TO b"})),
            ("mcp__db__run_query", json!({"query": "select 1; SET GLOBAL x = 1"})),
            ("mcp__mongo__run_query", json!({"query": "{\"updateMany\": \"c\", \"updates\": []}"})),
            ("mcp__mongo__run_query", json!({"query": "{ \"query\": {}, \"$out\": \"c\" }"})),
        ] {
            assert!(asks(tool, &input), "{tool} {input}");
        }
        for (tool, input) in [
            ("mcp__shop__query", json!({"query": "query Q($id: ID) { customer(id: $id) { name } }", "variables": "{\"id\": 1}"})),
            ("mcp__graph__execute_query", json!({"query": "MATCH (n) RETURN n LIMIT 5", "params": "{}"})),
            ("mcp__db__execute_query", json!({"query": "select a from b", "database": "main"})),
            ("mcp__db__execute_query", json!({"query": "desc b"})),
            ("mcp__shop__query", json!({"query": "fragment F on Customer { name } query { customers { ...F } }"})),
            ("mcp__db__execute_query", json!({"query": "-- all names\nselect a from b; select 2;"})),
            ("mcp__graph__run_query", json!({"query": "MATCH (a)-->(b) RETURN b"})),
            ("mcp__notion__query_database", json!({"database_id": "1f2e"})),
        ] {
            assert!(!asks(tool, &input), "{tool} {input}");
        }
        assert!(asks("mcp__shop__query", &json!({"query": "mutation { deleteCustomer(id: 1) { id } }"})));
        assert!(!asks("mcp__db__execute_sql", &json!({"query": "select updated_at from customers\nwhere id = 1"})));
        for text in ["How do I create middleware", "How to update and delete a row", "Update a row in the store", "With React, how do I create a context"] {
            assert!(!asks("mcp__context7__query-docs", &json!({"query": text})), "{text}");
            assert!(!asks("mcp__docs__query_docs", &json!({"query": text})), "{text}");
        }
    }
}
