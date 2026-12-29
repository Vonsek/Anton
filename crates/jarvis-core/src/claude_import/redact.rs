//! Removes passwords and keys from text before it is stored, shown or put in a prompt.
//! When a text can be read both ways it removes rather than leaks, but ordinary sentences stay readable.
//! It cannot find everything, and the page that uses it says so.
//! Every step moves forward, and looks only a short way ahead without removing anything. So a long text
//! takes time in proportion to its length.

const REMOVED: &str = "[removed]";
/// Keys that say what they are.
const PREFIXES: &[&str] = &["sk_live_", "sk_test_", "pk_live_", "pk_test_", "rk_live_", "rk_test_", "ghp_", "gho_", "ghs_", "ghu_", "ghr_", "github_pat_", "glpat-",
    "glrt-", "AKIA", "ASIA", "AIza", "eyJ", "whsec_", "ya29.", "dop_v1_", "SG.", "GOCSPX-", "shpat_", "shpss_", "dckr_pat_", "lin_api_", "xai-",
    "gsk_", "pplx-", "ATATT", "tskey-", "pypi-", "AGE-SECRET-KEY-", "$2a$", "$2b$", "$2y$", "$argon2", "$apr1$", "$pbkdf2", "$1$", "$5$", "$6$",
    "$y$", "$P$"];
/// Ordinary names can start like this too, such as npm_config_registry.
const WEAK_PREFIXES: &[&str] = &["sk-", "sk_", "pk_", "rk_", "xox", "npm_", "hf_", "sbp_", "ntn_", "figd_", "r8_", "sq0", "rnd_"];
/// Any value given to these is removed.
const PASSWORDS: &[&str] = &["password", "passwords", "passwd", "passphrase", "passcode", "pwd", "lösenord", "lösenordet", "lösenorden", "losenord", "losenordet",
    "lösen", "pinkod", "pinkoden", "pincode", "portkod", "portkoden", "engångskod", "engångskoden", "passwort", "kennwort", "contraseña",
    "wachtwoord"];
/// Only a value that looks like a key is removed after these in a sentence. In settings and code, almost any value is.
const KEYS: &[&str] = &["token", "secret", "apikey", "accesskey", "secretkey", "privatekey", "accountkey", "sharedkey", "signingkey", "encryptionkey", "authkey",
    "masterkey", "sessionkey", "accesssignature", "signature", "credential", "credentials", "cookie", "nyckel", "nyckeln"];
/// Names in databases and programs that end with "key".
const OTHER_KEYS: &[&str] = &["primary", "foreign", "sort", "cache", "partition", "unique", "public", "hot", "short", "row", "group", "idempotency", "translation",
    "object", "storage"];
/// Words that follow in a sentence about a password, or stand for one. They are not a password.
const PLAIN: &str = " the a an and or not no now in on at to for of by with from as is are was be been it its this that your my our their too very only also must \
    should can will may has have had if when where then stored saved kept set unset sent shown hidden visible encrypted hashed plain wrong right \
    correct incorrect invalid valid missing empty required optional needed unknown unchanged changed reset rotated expired weak strong short long \
    string str text null none nil true false undefined bool field flag option prompt hash same different safe secure here there gone ready working \
    still just already being never always done important used use created generated handled checked passed read blank enough simple easy case fel \
    rätt korrekt ogiltigt giltigt sparat sparas lagrat lagras satt krypterat hashat synligt dolt borta tomt obligatoriskt valfritt okänt bytt ändrat \
    för kort långt svagt starkt säkert samma inte ej nu redan också bara det den en ett och eller i på till från av med om som att jag du vi kan ska \
    måste har hade vara är här där aldrig alltid klart viktigt nytt gammalt enkelt svårt använt skapat genererat tillräckligt minst saknas krävs \
    behövs finns skickas visas ändras byts används glömts hashas krypteras ligger står gäller funkar fungerar direkt genast snabbt ofta sedan snart \
    regelbundet manuellt automatiskt hårdkodat hårdkodad hårdkodade hardcoded hard-coded ";
/// What settings and code hold instead of a password.
const TYPES: &str = " string str text char varchar nvarchar bytes option some vec bool boolean int integer number null none nil true false undefined any unknown \
    required optional missing empty set unset include omit same origin redacted hidden await new function async return input ";
/// May stand between "is" and the password: "the password is now x".
const NOW: &[&str] = &["nu", "now", "numera", "currently", "alltså"];
/// A sentence about how a password should be made.
const RULES: &[&str] = &["tecken", "siffr", "bokst", "character", "digit", "letter", "symbol", "minst", "least", "must", "måste"];
const LINKS: &[&str] = &["is", "är", "was", "var", "becomes", "blir", "heter", "lyder"];
const PLACES: &[&str] = &["till", "för", "på", "i", "hos", "to", "for", "of", "on", "at", "in", "from"];
const USERS: &[&str] = &["user", "username", "användare", "användarnamn", "login", "inlogg", "konto", "account", "mail", "email", "e-post"];
const ALGORITHMS: &[&str] = &["sha256", "sha512", "argon2", "argon2id", "oauth2", "base64", "pbkdf2", "bcrypt2"];
const SCHEMES: &[&str] = &["basic", "bearer", "token", "digest", "negotiate", "apikey", "ntlm", "hawk", "aws4-hmac-sha256"];
/// A text with one of these is about logging in, so a code in it is a secret.
const LOGIN: &[&str] = &["logga", "login", "inlogg", "log in", "sign in", " sms", "verifi", "2fa", "tvåfaktor", "two-factor", "engång", "one-time", "autentis",
    "authentic", "bankid", "pinkod", "larmet", "dörren", "kassaskåp"];
/// Codes for something that is locked.
const LOCKS: &[&str] = &["larmkod", "dörrkod", "grindkod", "låskod", "entrékod", "garagekod"];
/// "Error code" and "status code" are not secret.
const OTHER_CODES: &[&str] = &["error", "status", "http", "exit", "return", "response", "postal", "zip", "country", "area", "source"];
const SPARE_CODES: &[&str] = &["reservkoder", "reservkoderna", "backupkoder", "backupkoderna", "återställningskoder", "återställningskoderna"];
/// Links here hold the name of a document, not a key.
const DOCUMENTS: &[&str] = &["google.com", "notion.so", "notion.site", "figma.com", "github.com", "gitlab.com", "youtube.com", "youtu.be", "claude.ai", "chatgpt.com",
    "dropbox.com", "miro.com", "atlassian.net", "linear.app", "sharepoint.com", "microsoft.com", "apple.com", "wikipedia.org"];
/// Code that reads a value from somewhere else starts like this.
const ROOTS: &[&str] = &["req", "request", "process", "os", "self", "this", "config", "env", "settings", "ctx", "params", "options", "opts", "props", "secrets",
    "vars", "args", "import"];
const COLUMNS: &[&str] = &["varchar", "nvarchar", "char", "nchar", "varbinary", "binary", "character", "string", "text"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Password,
    Key,
    /// A name that ends with "key" but seldom holds a secret.
    OtherKey,
    /// A PIN or a one-time code: four to eight digits.
    Code,
}

/// Programs that take a password in a short option.
#[derive(Clone, Copy, PartialEq)]
enum Tool { Mysql, Pass, Docker, Login, Curl, Redis, Zip }

/// A name such as "password" was read, and its value may follow a few words later.
#[derive(Clone, Copy)]
struct Near {
    kind: Kind,
    words: u8,
    /// Nothing has come between.
    direct: bool,
    /// "is" gives the value, as in "the password for the router is x".
    linked: bool,
    place: bool,
    /// The name says that a code is for logging in. If not, the text around it must.
    login: bool,
}

/// How the name before a value was written.
struct Name<'a> {
    after: &'a str,
    /// Settings or code, where a value is seldom an ordinary word.
    strict: bool,
    /// The first word of its line in small letters, as in a settings file.
    first: bool,
    /// The value can be several words.
    prose: bool,
    /// All that follows is one value, as after "passphrase".
    phrase: bool,
    /// The first word of its line with a capital, as in a note: "Password: x".
    title: bool,
}

fn between_words(c: char) -> bool {
    c.is_whitespace() || "\"'`,;()[]{}<>|\\/=&:：@?#*".contains(c)
}

fn has(text: &str, kind: impl Fn(char) -> bool) -> bool { text.chars().any(kind) }
fn letter(text: &str) -> bool { has(text, char::is_alphabetic) }
fn digit(text: &str) -> bool { has(text, |c| c.is_ascii_digit()) }
fn digits(text: &str) -> bool { !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) }
fn symbol(text: &str) -> bool { has(text, |c| "@#$%^&*!~".contains(c)) }
fn trimmed(text: &str) -> &str { text.trim_matches(|c: char| ".,;:!?\"'`)(]}>*".contains(c)) }
fn to_space(text: &str) -> usize { text.find(char::is_whitespace).unwrap_or(text.len()) }
fn line_of(text: &str) -> &str { text.split('\n').next().unwrap_or_default() }

/// The start of a text, at most `max` bytes.
fn start(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) { end -= 1; }
    &text[..end]
}

/// The end of a text, at most `max` bytes.
fn end(text: &str, max: usize) -> &str {
    let mut from = text.len().saturating_sub(max);
    while !text.is_char_boundary(from) { from += 1; }
    &text[from..]
}

fn is_plain(text: &str) -> bool {
    let word = trimmed(text);
    !word.is_empty() && word.len() <= 24 && !word.contains(' ') && PLAIN.contains(&format!(" {} ", word.to_lowercase()))
}

/// `string`, `Option<String>` or `same-origin`.
fn is_type(text: &str) -> bool {
    let word = trimmed(text);
    word.len() <= 24 && letter(word) && word.to_lowercase().split(|c: char| !c.is_alphanumeric()).all(|p| p.is_empty() || TYPES.contains(&format!(" {p} ")))
}

fn bare(word: &str) -> String { word.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect() }

fn kind_of(word: &str, before: &str) -> Option<Kind> {
    if word.len() < 3 && !word.eq_ignore_ascii_case("pw") { return None; }
    let (lower, name) = (word.to_lowercase(), bare(word));
    if PASSWORDS.iter().any(|p| name.ends_with(p)) || matches!(name.as_str(), "pw" | "mnemonic" | "seedphrase")
        || ["_pass", "-pass", ".pass", "_pw", "-pw"].iter().any(|p| lower.ends_with(p))
        || matches!(before, "seed" | "recovery" | "secret" | "backup") && name == "phrase"
    {
        Some(Kind::Password)
    } else if KEYS.iter().any(|k| name.ends_with(k)) || word.ends_with("Pass") || matches!(name.as_str(), "pass" | "sig" | "jwt" | "sessionid")
        || matches!(before, "api" | "access" | "secret" | "private" | "account" | "license") && name == "key"
    {
        Some(Kind::Key)
    } else if lower.ends_with("_key") || word.ends_with("Key") {
        let setting = word == word.to_uppercase() && !OTHER_KEYS.iter().any(|k| name.starts_with(k));
        Some(if setting { Kind::Key } else { Kind::OtherKey })
    } else if matches!(name.as_str(), "pin" | "otp" | "2fa" | "kod" | "koden") || name == "code" && !OTHER_CODES.contains(&before)
        || name.ends_with("skod") || name.ends_with("skoden") || is_lock(&name)
    {
        Some(Kind::Code)
    } else {
        None
    }
}

fn is_lock(name: &str) -> bool { LOCKS.iter().any(|l| name.strip_suffix("en").unwrap_or(name).ends_with(l)) }

/// The name itself says that the code is for logging in. "code" and "kod" do not.
fn is_login_code(word: &str, before: &str) -> bool {
    let name = bare(word);
    matches!(name.as_str(), "pin" | "otp" | "2fa") || is_lock(&name)
        || ["ingskod", "ingskoden", "hetskod", "hetskoden", "gångskod", "gångskoden"].iter().any(|e| name.ends_with(e))
        || ["verification", "security", "login", "sms", "pin", "one-time", "2fa", "access"].contains(&before)
}

fn about_login(text: &str) -> bool {
    let lower = text.to_lowercase();
    LOGIN.iter().any(|w| lower.contains(w))
}

/// The text just before or after a code is about logging in.
fn in_login(before: &str, after: &str) -> bool {
    about_login(end(before, 200)) || about_login(line_of(start(after, 120)))
}

fn is_identifier(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphabetic() || c == '_') && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Code that gets the value from somewhere else, so there is nothing to remove: `req.body.password`, `${PASS}`, `varchar(255)`.
fn is_code(value: &str) -> bool {
    if value.len() > 200 { return false; }
    let value = value.trim_end_matches([';', ',']).trim_start_matches(['&', '*']);
    if ["${", "$(", "{{", "%("].iter().any(|s| value.starts_with(s)) { return true; }
    if let Some(name) = value.strip_prefix('$') {
        return is_identifier(name) && (name.len() > 2 && name == name.to_uppercase() || kind_of(name, "").is_some());
    }
    if let Some(name) = value.strip_prefix('<') {
        return name.trim_end_matches('>').chars().all(|c| c.is_alphabetic() || "-_ ".contains(c));
    }
    let at = value.find(['(', '[']);
    let path = at.map_or(value.trim_end_matches([')', '}']), |at| &value[..at]).replace("::", ".").replace("?.", ".").replace('!', "");
    let steps: Vec<&str> = path.split('.').collect();
    if !steps.iter().all(|s| is_identifier(s)) { return false; }
    let Some(at) = at else {
        return steps.len() > 1 && (ROOTS.contains(&steps[0].to_lowercase().as_str()) || kind_of(steps[steps.len() - 1], "").is_some());
    };
    let given = value[at + 1..].trim_end_matches([')', ']']);
    if given.contains(['"', '\'', '`']) {
        // getenv("API_KEY") names a setting. Any other text can be the secret itself.
        let name = given.trim_matches(['"', '\'', '`']);
        return !name.is_empty() && name.chars().all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit());
    }
    given.is_empty() || steps.len() > 1 || COLUMNS.contains(&steps[0].to_lowercase().as_str()) || kind_of(given, "").is_some()
}

fn is_value(kind: Kind, value: &str, strict: bool) -> bool {
    if is_type(value) || !strict && is_plain(value) { return false; }
    let long = value.chars().count();
    match kind {
        Kind::Password => has(value, char::is_alphanumeric) || long >= 3,
        Kind::Code => {
            let code: String = value.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
            digits(&code) && (4..=8).contains(&code.len())
        }
        Kind::Key | Kind::OtherKey => long >= 20 || digit(value) && (long >= 8 || long >= 6 && letter(value))
            || strict && kind == Kind::Key && long >= 6 && !digits(value),
    }
}

/// A word next to "password" that is hardly part of the sentence, such as "hunter2".
fn is_odd(kind: Kind, text: &str, direct: bool) -> bool {
    let word = trimmed(text);
    let long = word.chars().count();
    if kind == Kind::Code || word.contains(['/', '\\', '(']) || ALGORITHMS.contains(&word.to_lowercase().as_str()) { return false; }
    if kind != Kind::Password { return long >= 12 && letter(word) && digit(word) && !word.contains('.'); }
    let version = word.trim_start_matches('v').chars().all(|c| c.is_ascii_digit() || c == '.');
    let file = word.rsplit_once('.').is_some_and(|(_, end)| (1..=4).contains(&end.len()) && end.chars().all(|c| c.is_ascii_alphabetic()));
    direct && long >= 4 && digits(word) || long >= 5 && letter(word) && !version && !file && (digit(word) || symbol(word))
}

/// Where the value starts after a name: `password: x`, `"password": "x"`, `PASS=x`, `password (admin): x`, `<password>x`.
fn after_sign(rest: &str, tag: bool) -> Option<usize> {
    let skip = |t: &str| t.len() - t.trim_start_matches(|c: char| " \t\"'`*)]\\".contains(c)).len();
    if tag && rest.starts_with('>') { return Some(1); }
    let mut at = skip(rest);
    if rest[at..].starts_with('(') {
        let end = rest[at..].char_indices().take(40).find(|(_, c)| *c == ')')?.0;
        at += end + 1;
        at += skip(&rest[at..]);
    }
    let t = &rest[at..];
    if t.starts_with("::") { return None; }
    [":=", "=>", "==", "=", ":", "："].iter().find(|s| t.starts_with(**s)).map(|s| at + s.len())
}

/// Where the text inside a quote ends: at the closing quote, a few lines down if need be, or else at the end of the line.
fn closing(inside: &str, quote: &str) -> usize {
    let mark = quote.chars().last().unwrap_or('"');
    let (mut from, mut line, mut lines) = (0, None, 0);
    while let Some(found) = inside[from..].find(['\n', mark]) {
        let at = from + found;
        from = at + 1;
        if inside[at..].starts_with('\n') {
            let first = *line.get_or_insert(at);
            lines += 1;
            if lines > 5 || at > 500 || inside[from..].starts_with('\n') { return first; }
        } else if inside[..at].ends_with('\\') {
            // An escaped quote is part of the value, unless the first one was escaped too.
            if quote.len() > 1 { return at - 1; }
        } else if let Some(first) = line {
            // Further down it can also open something else.
            let ends = inside[from..].chars().next().is_none_or(|c| " \t\n,;)}]".contains(c));
            let opens = inside[..at].ends_with(|c: char| c.is_whitespace() || ":=([{,".contains(c));
            return if ends && !opens { at } else { first };
        } else {
            return at;
        }
    }
    line.unwrap_or(inside.len())
}

/// The value as start and end, and whether it was in quotes. Without quotes it goes on up to whitespace.
fn value_at(rest: &str, from: usize) -> Option<(usize, usize, bool)> {
    let body = rest[from..].trim_start_matches(|c: char| c == '*' || c.is_whitespace());
    let start = rest.len() - body.len();
    let skipped = rest[from..start].matches('\n').count();
    if body.is_empty() || body.starts_with(REMOVED) || skipped > 1 || skipped == 1 && rest[..from].ends_with(['=', '>']) { return None; }
    for quote in ["\\\"", "\"", "'", "`"] {
        let Some(inside) = body.strip_prefix(quote) else { continue };
        if inside.starts_with(REMOVED) { return None; }
        let close = closing(inside, quote);
        let start = start + quote.len();
        return (close > 0).then_some((start, start + close, true));
    }
    if body.strip_prefix('{').is_some_and(|more| more.is_empty() || more.starts_with(|c: char| c == '"' || c.is_whitespace())) { return None; }
    if let Some(list) = body.strip_prefix('[') {
        if list.starts_with(REMOVED) { return None; }
        if let Some(close) = line_of(self::start(list, 500)).find(']').filter(|at| *at > 0) {
            return (!list[..close].contains(REMOVED)).then_some((start + 1, start + 1 + close, true));
        }
    }
    let tag = from == 1 && rest.starts_with('>');
    let word = &body[..body.find(|c: char| c.is_whitespace() || tag && c == '<').unwrap_or(body.len())];
    // The next line of a list of settings, not a value.
    if skipped == 1 && (word.ends_with(':') || ["-", "|", "#", "##"].contains(&word)) { return None; }
    let word = word.trim_end_matches(|c: char| "\"'`,;)}]>".contains(c));
    (!word.is_empty()).then_some((start, start + word.len(), false))
}

/// `CancellationToken,`: the name of a type, which ends like the name of the setting. A key is no such words.
fn is_class(value: &str) -> bool {
    let name = value.trim_end_matches([',', ';', ')']);
    name.len() < value.len() && name.starts_with(char::is_uppercase) && name.chars().all(char::is_alphabetic)
        && name.chars().filter(|c| c.is_uppercase()).count() > 1 && matches!(kind_of(name, ""), Some(Kind::Key | Kind::OtherKey))
}

/// "correct horse battery staple" begins with an ordinary word, but is not a sentence about a password.
fn is_odd_phrase(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    (3..=8).contains(&words.len()) && !digit(line) && words.iter().filter(|w| is_plain(w)).count() * 2 <= words.len()
        && !words.iter().any(|w| { let w = w.to_lowercase(); RULES.iter().any(|r| w.starts_with(r)) })
}

/// `1. witch 2. collapse`, also with each word on a line of its own. The end of the last word.
fn numbered(text: &str, from: usize) -> Option<usize> {
    let count = |line: &str| line.bytes().take_while(u8::is_ascii_digit).count();
    let is_item = |line: &str| { let line = line.trim_start(); (1..=2).contains(&count(line)) && line[count(line)..].starts_with(['.', ')']) };
    let (mut at, mut end) = (from, None);
    // A phrase has at most 24 words.
    for line in text[from..].split_inclusive('\n').take(24) {
        let line = start(line, 500);
        if !is_item(line) { break; }
        end = Some(at + line.trim_end().len());
        at += line.len();
        if !line.ends_with('\n') { break; }
    }
    end
}

/// The end of the words that belong to a password of several words, from its first word. `stop` ends it at an ordinary word.
fn phrase(text: &str, from: usize, first: usize, whole: bool, stop: bool) -> usize {
    let (mut end, mut words) = (first, 1);
    let mut read = first + to_space(&text[first..]);
    while words <= 24 && !text[from..read].ends_with(|c: char| ",;.!?)\"'`".contains(c)) {
        let more = text[read..].trim_start_matches([' ', '\t']);
        let word = &more[..to_space(more)];
        if word.is_empty() || word.ends_with(':') || word.contains('=') || word.starts_with(|c: char| "|(\"-–—#/[<".contains(c))
            || USERS.contains(&word.to_lowercase().as_str()) || kind_of(word, "") == Some(Kind::Password) || stop && is_plain(word) { break; }
        words += 1;
        let at = text.len() - more.len();
        read = at + word.len();
        end = at + word.trim_end_matches(|c: char| ",;.!?)\"'`".contains(c)).len();
    }
    // More words than this are a sentence.
    if whole || words <= 8 { end } else { first }
}

/// The value of a name that says so, unless it is a word in a sentence or code that reads it from somewhere else.
fn given(name: &Name, at: usize, kind: Kind, strict: bool, link: bool) -> Option<(usize, usize)> {
    let after = name.after;
    let (start, mut end, quoted) = value_at(after, at)?;
    let whole = if quoted { &after[start..end] } else { &after[start..end + to_space(&after[end..])] };
    if (!quoted || whole.starts_with(['$', '{'])) && is_code(whole) { return None; }
    if kind == Kind::Code && !quoted { end = start + after[start..end].trim_end_matches(['.', '!', '?']).len(); }
    let value = &after[start..end];
    let strict = strict || quoted || name.strict || kind == Kind::Key && name.first;
    if quoted { return is_value(kind, value, strict).then_some((start, end)); }
    if kind == Kind::Key && is_class(whole) { return None; }
    if kind == Kind::Password && name.phrase {
        if let Some(end) = numbered(after, start) { return Some((start, end)); }
    }
    if kind == Kind::Password && name.title && !is_type(value) {
        if is_plain(value) && is_odd_phrase(line_of(self::start(&after[start..], 200))) { return Some((start, phrase(after, start, end, false, false))); }
        if digit(value) || symbol(value) { return is_value(kind, value, strict).then(|| (start, phrase(after, start, end, false, true))); }
    }
    if kind == Kind::Password && name.prose && !is_type(value) && (name.phrase || !digit(value) && !symbol(value) && is_value(kind, value, strict)) {
        return Some((start, phrase(after, start, end, name.phrase, link)));
    }
    if matches!(kind, Kind::Password | Kind::Code) && digits(value) && value.len() <= 4 && after[end..].starts_with([' ', '-']) {
        // 482 193
        let more = &after[end + 1..];
        let long = more.bytes().take(5).take_while(u8::is_ascii_digit).count();
        if (1..=4).contains(&long) && !more[long..].starts_with(char::is_alphanumeric) { end += 1 + long; }
    }
    is_value(kind, &after[start..end], strict).then_some((start, end))
}

/// `password: |` in YAML, with the value on the indented lines below.
fn block_at(rest: &str, from: usize, indent: usize) -> Option<(usize, usize)> {
    let body = rest[from..].trim_start_matches([' ', '\t']).strip_prefix(['|', '>'])?;
    let body = body.trim_start_matches(|c: char| "+-0123456789".contains(c)).trim_start_matches([' ', '\t']).strip_prefix('\n')?;
    let (mut at, mut found) = (rest.len() - body.len(), None);
    for line in body.split_inclusive('\n') {
        let text = line.trim();
        if !text.is_empty() {
            let deep = line.len() - line.trim_start_matches([' ', '\t']).len();
            if deep <= indent || found.is_none() && text.starts_with(REMOVED) { break; }
            let start = found.map_or(at + deep, |(start, _)| start);
            found = Some((start, at + line.trim_end().len()));
        }
        at += line.len();
    }
    found
}

/// `passwords:` with one value on each line below. Returns the lines without them, and where they end.
fn list_at(rest: &str, from: usize, kind: Kind) -> Option<(String, usize)> {
    let body = rest[from..].trim_start_matches([' ', '\t']).strip_prefix('\n')?;
    let mut at = rest.len() - body.len();
    let mut out = rest[from..at].to_owned();
    let first = at;
    for line in body.split_inclusive('\n') {
        let Some(item) = line.trim_start_matches([' ', '\t']).strip_prefix("- ") else { break };
        let text = item.trim();
        let inside = text.trim_matches(['"', '\'', '`']);
        let quoted = text.len() > inside.len() + 1;
        let setting = text.ends_with(':') || text.contains(": ") || text == REMOVED;
        out.push_str(&line[..line.len() - item.len()]);
        if !setting && (quoted || text.split_whitespace().count() <= 2) && is_value(kind, inside, true) {
            out.push_str(REMOVED);
            out.push_str(&item[item.trim_end().len()..]);
        } else {
            out.push_str(&redact(item));
        }
        at += line.len();
    }
    (at > first).then_some((out, at))
}

/// All that follows in a header, to the end of the line or of the quote it is in, if its first part is `wanted`.
fn header_at(rest: &str, from: usize, around: Option<char>, wanted: impl Fn(&str) -> bool) -> Option<(usize, usize)> {
    let is_quote = |c: &char| "\"'`".contains(*c);
    let body = rest[from..].trim_start_matches(|c: char| " \t\\".contains(c));
    let quote = body.chars().next().filter(is_quote).or(around.filter(is_quote));
    let body = body.trim_start_matches(['"', '\'', '`']);
    let start = rest.len() - body.len();
    let size = |text: &str| text.find(|c: char| c == '\n' || Some(c) == quote).unwrap_or(text.len());
    let first = self::start(body, 300);
    wanted(&first[..size(first)]).then(|| (start, start + size(body)))
}

fn mixed(part: &str) -> bool {
    has(part, |c| c.is_ascii_uppercase()) && has(part, |c| c.is_ascii_lowercase()) && digit(part)
}

fn run(text: &str, more: &str) -> usize {
    text.find(|c: char| !c.is_ascii_alphanumeric() && !more.contains(c)).unwrap_or(text.len())
}

/// Words and years, as in the name of a file. A random key changes between letters and digits after a few characters.
fn is_wordy(text: &str) -> bool {
    let (mut runs, mut count, mut last) = (0, 0, ' ');
    for c in text.chars() {
        let now = if c.is_ascii_digit() { 'd' } else if c.is_uppercase() { 'u' } else if c.is_lowercase() { 'l' } else { ' ' };
        if now != ' ' {
            count += 1;
            if now != last && (last, now) != ('u', 'l') { runs += 1; }
        }
        last = now;
    }
    runs > 0 && count * 2 >= runs * 7
}

/// `config_registry` or `user_id_2024`: only words and short numbers.
fn is_name(text: &str) -> bool {
    text.split(['_', '-', '.']).all(|p| {
        let rest = p.chars().skip(1).collect::<String>();
        p.is_empty() || digits(p) && p.len() <= 4
            || p.chars().count() <= 14 && p.chars().all(char::is_alphabetic) && (!has(&rest, char::is_uppercase) || !has(p, char::is_lowercase))
    })
}

/// How much of the text is a key that can be recognized without a name. `fresh` is false inside a run that was already judged.
fn own_key(text: &str, word: &str, fresh: bool, document: bool) -> usize {
    if word.len() >= 3 && PREFIXES.iter().any(|p| word.starts_with(p)) || word.len() >= 3 && WEAK_PREFIXES.iter().any(|p| word.strip_prefix(p).is_some_and(|rest| !is_name(rest))) {
        let long = text[..run(text, "+/=_.~$%-")].trim_end_matches('.').len();
        if long >= 12 && (long >= 20 || digit(&text[..long])) { return long; }
    }
    // A Telegram bot.
    let id = word.strip_prefix("bot").unwrap_or(word);
    if digits(id) && (8..=10).contains(&id.len()) {
        if let Some(rest) = text[word.len()..].strip_prefix(':') {
            let long = run(rest, "_-");
            if long >= 30 { return word.len() + 1 + long; }
        }
    }
    if document { return 0; }
    let count = |part: &str| part.bytes().filter(u8::is_ascii_digit).count();
    let random = |part: &str| part.is_ascii() && (part.len() >= 24 && mixed(part) && count(part) >= 3
        || part.len() >= 16 && word.len() >= 32 && mixed(part)
        || part.len() >= 32 && count(part) >= 3 && has(part, |c| matches!(c.to_ascii_lowercase(), 'g'..='z'))) && !is_wordy(part);
    if word.split(['-', '_', '.']).any(random) { return run(text, "+/=_-").max(word.len()); }
    if fresh {
        let whole = &text[..run(text, "+/=")];
        if whole.len() >= 40 && mixed(whole) && count(whole) >= 3 && !is_wordy(whole)
            && (whole.contains('+') || whole.ends_with('=') || whole.split('/').any(|p| p.len() >= 16 && mixed(p) && !is_wordy(p)))
        {
            return whole.len();
        }
    }
    0
}

/// The start of an address up to its path. Reads at most 512 bytes.
fn server_of(text: &str) -> &str {
    let text = start(text, 512);
    &text[..text.find(|c: char| c.is_whitespace() || "\"'`<>/?#".contains(c)).unwrap_or(text.len())]
}

/// `scheme://user:password@host`: the part before the password, and where the host starts. Reads at most 512 bytes.
fn address(scheme: &str, text: &str) -> Option<(String, usize)> {
    let chunk = start(text, 512);
    // file:///R:/work/node_modules/@types
    if scheme == "file" { return None; }
    chunk.find('@')?;
    let chunk = &chunk[..chunk.find(|c: char| c.is_whitespace() || "\"'`<>".contains(c)).unwrap_or(chunk.len())];
    let server = server_of(chunk);
    // A password with a slash in it is not a valid web address, but people write them.
    let odd = || server.split_once(':').is_some_and(|(_, port)| !port.starts_with(|c: char| c.is_ascii_digit())).then(|| chunk.rfind('@')).flatten();
    let host = if scheme.starts_with("http") || scheme.starts_with("ws") { server.rfind('@').or_else(odd) } else { chunk.rfind('@') }?;
    let first = chunk.find('@')?;
    let Some(colon) = chunk[..first].find(':') else {
        // https://key@host
        return is_value(Kind::Key, &chunk[..first], false).then(|| (REMOVED.to_owned(), first));
    };
    if colon + 1 == host { return None; }
    let user = &chunk[..colon];
    Some((format!("{}:{REMOVED}", if own_key(user, user, true, false) > 0 { REMOVED } else { user }), host))
}

fn tool_of(word: &str) -> Option<Tool> {
    Some(match word.strip_suffix(".exe").unwrap_or(word) {
        "mysql" | "mysqldump" | "mysqladmin" | "mariadb" | "mariadb-dump" | "7z" => Tool::Mysql,
        "sshpass" | "mongo" | "mongosh" | "mongodump" | "mongorestore" => Tool::Pass,
        "docker" | "podman" | "nerdctl" | "helm" => Tool::Docker,
        "curl" => Tool::Curl,
        "redis-cli" => Tool::Redis,
        "zip" | "unzip" | "mosquitto_pub" | "mosquitto_sub" => Tool::Zip,
        _ => return None,
    })
}

/// "lösenord sommarkatt": Swedish never puts two nouns after each other, so the second one is the password.
/// In English only next to a user name, as in "username bo password x".
/// At the start of a line also after a dash or in the next cell: "password - x", "| password | x |". `opens` tells that.
fn next_word(name: &Name, word: &str, before: &str, user: u8, opens: bool) -> Option<(usize, usize)> {
    let after = name.after;
    let from = after.len() - after.trim_start_matches([' ', '\t']).len();
    let sign = ["|", "->", "- ", "–", "—"].iter().find(|s| opens && after[from..].starts_with(**s));
    let (start, end, quoted) = value_at(after, sign.map_or(0, |s| from + s.len()))?;
    if quoted || after[..start].contains('\n') { return None; }
    let value = &after[start..end];
    if digits(value) { return given(name, 0, Kind::Password, false, false).filter(|(start, end)| end - start >= 4); }
    let value = value.trim_end_matches(['.', '!', '?']);
    let (full, end) = (start + to_space(&after[start..]), start + value.len());
    let swedish = ["lösenord", "losenord", "lösen", "pinkod", "portkod"].iter().any(|e| bare(word).ends_with(e));
    let ends = full != end && after[end..].starts_with(['.', ',', ';', '!']) || after[full..].is_empty() || after[full..].starts_with('\n')
        || sign.is_some() && line_of(self::start(&after[full..], 80)).trim_matches([' ', '\t', '|']).is_empty();
    let place = self::start(&after[full..], 30).split_whitespace().next().is_some_and(|w| PLACES.contains(&w.to_lowercase().as_str()));
    let verb = ["ar", "er", "as", "s"].iter().any(|e| value.ends_with(e));
    (value.chars().all(char::is_alphabetic) && value.chars().count() >= 5 && !is_plain(value) && !USERS.contains(&value.to_lowercase().as_str())
        && ((swedish || sign.is_some()) && (ends || place && !verb && sign.is_none()) || user == 2 && !is_plain(before))).then_some((start, end))
}

pub fn redact(text: &str) -> String {
    let text = without_blocks(&text.replace("\r\n", "\n"));
    let (mut out, mut rest) = (String::with_capacity(text.len()), text.as_str());
    // `rest` only gets shorter, so its length says how far the text has been judged.
    let (mut near, mut before, mut judged): (Option<Near>, String, usize) = (None, String::new(), text.len());
    let (mut tool, mut document): (Option<Tool>, bool) = (None, false);
    // A field called "name" named a password, so the field called "value" holds it.
    let mut named = false;
    // Words since "user".
    let mut user = 9_u8;
    while !rest.is_empty() {
        if let Some(server) = rest.strip_prefix("://") {
            out.push_str("://");
            rest = server;
            if let Some((safe, host)) = address(&before, rest) {
                out.push_str(&safe);
                rest = &rest[host..];
            }
            let host = server_of(rest).trim_start_matches('@').split(':').next().unwrap_or_default().to_lowercase();
            document = before.starts_with("http") && DOCUMENTS.iter().any(|d| host.strip_suffix(d).is_some_and(|sub| sub.is_empty() || sub.ends_with('.')));
            near = None;
            continue;
        }
        let gap = rest.char_indices().find(|(at, c)| !between_words(*c) || *c == ':' && rest[*at..].starts_with("://"));
        let gap = &rest[..gap.map_or(rest.len(), |(at, _)| at)];
        if has(gap, |c| c.is_whitespace() || "?#\"'`<>)".contains(c)) { document = false; }
        if gap.contains("\n\n") || has(gap, |c| ",;()[]{}?".contains(c)) { near = None; }
        if gap.contains('\n') && !gap.contains("\\\n") || gap.contains([';', '|']) || gap.contains("&&") { tool = None; }
        if gap.contains("\n\n") || gap.contains('}') { named = false; }
        out.push_str(gap);
        rest = &rest[gap.len()..];
        if rest.starts_with("://") { continue; }
        let word = &rest[..rest.find(between_words).unwrap_or(rest.len())];
        if word.is_empty() { continue; }

        let fresh = rest.len() <= judged;
        let long = own_key(rest, word, fresh, document);
        if long > 0 {
            out.push_str(REMOVED);
            rest = &rest[long..];
            (near, before) = (None, String::new());
            continue;
        }
        if fresh { judged = rest.len() - run(rest, "+/="); }

        let (lower, plain) = (word.to_lowercase(), bare(word));
        let after = &rest[word.len()..];
        let tag = out.ends_with('<');
        let sign = after_sign(after, tag);
        let equals = !tag && sign.is_some_and(|at| after[..at].ends_with(['=', '>']));
        let spaced = after.starts_with([' ', '\t']);
        let quoted = after.starts_with(['"', '\'', '\\']);
        let around = out.chars().last();
        // "$PWD" and "$(pwd)" are the folder.
        let kind = kind_of(word, &before).filter(|_| plain != "pwd" || !word.starts_with('$') && !out.ends_with("$(") && !out.ends_with("${"));
        let line = if kind.is_some() { end(&out, 200).rsplit('\n').next().unwrap_or_default() } else { "" };
        let first = kind.is_some() && line.trim_matches([' ', '-']).is_empty() && word.starts_with(char::is_lowercase);
        // At most one word comes before it: "WiFi password - x".
        let opens = kind.is_some() && line.trim_matches(|c: char| " \t|-*#>".contains(c)).split_whitespace().count() <= 1;
        let title = opens && line.trim_matches(|c: char| " \t|-*#>".contains(c)).is_empty() && word.starts_with(char::is_uppercase);
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let capitals = word.chars().skip(1).any(char::is_uppercase);
        let name = || Name {
            after,
            strict: equals || quoted || word.trim_matches('-').contains(['_', '-']) || capitals && lower != "pass",
            first,
            prose: !equals || !capitals && word.starts_with(char::is_uppercase) || lower.starts_with("lösen") || lower.starts_with("losen"),
            phrase: ["passphrase", "phrase", "mnemonic"].iter().any(|e| plain.ends_with(e)),
            title,
        };
        user = if USERS.contains(&lower.as_str()) { 0 } else { (user + 1).min(9) };
        if let Some(found) = tool_of(&lower) { tool = Some(found); }
        if tool == Some(Tool::Docker) && lower == "login" { tool = Some(Tool::Login); }
        let curl = tool == Some(Tool::Curl);
        let option = matches!((tool, word), (Some(Tool::Pass | Tool::Login), "-p") | (Some(Tool::Redis), "-a") | (Some(Tool::Zip), "-P")) && spaced
            || matches!(tool, Some(Tool::Mysql | Tool::Pass)) && word == "-p" && after.starts_with(['"', '\'']);

        let mut lines = None;
        let found = if lower.ends_with("authorization") {
            let known = |value: &str| value.split_once(' ').is_some_and(|(scheme, _)| SCHEMES.contains(&scheme.to_lowercase().as_str()));
            sign.and_then(|at| header_at(after, at, around, known))
        } else if matches!(plain.as_str(), "cookie" | "setcookie") && sign.is_some() && !equals {
            sign.and_then(|at| header_at(after, at, around, |value| value.contains('=')))
        } else if plain.ends_with("cookie") && (sign.is_some() || word.starts_with("--") && spaced) {
            value_at(after, sign.unwrap_or(0)).filter(|(start, end, quoted)| (*quoted || !equals) && after[*start..*end].contains('='))
                .map(|(start, end, _)| (start, end)).or_else(|| given(&name(), sign?, Kind::Key, false, false))
        } else if (lower == "bearer" || lower == "basic") && spaced {
            given(&name(), 0, Kind::Key, false, false).filter(|(start, end)| lower == "bearer" || mixed(&after[*start..*end]))
        } else if (matches!(word, "-u" | "--user" | "--proxy-user") || curl && word == "-U") && (spaced || equals) {
            let short = self::start(after, 500);
            sign.filter(|_| equals).or(spaced.then_some(0)).filter(|at| *at <= short.len()).and_then(|at| value_at(short, at)).and_then(|(start, end, _)| short[start..end].find(':').map(|at| (start + at + 1, end)))
                .filter(|(start, end)| {
                    let password = &short[*start..*end];
                    !password.is_empty() && !password.starts_with("//") && !short[*start..].starts_with(REMOVED) && (curl || !digits(password)) && !is_code(password)
                })
        } else if curl && word == "-b" && spaced {
            value_at(after, 0).filter(|(start, end, _)| after[*start..*end].contains('=')).map(|(start, end, _)| (start, end))
        } else if curl && word.starts_with("-u") && after.starts_with(':') {
            value_at(after, 1).map(|(start, end, _)| (start, end))
        } else if option {
            given(&Name { prose: false, ..name() }, 0, Kind::Password, false, false)
        } else if matches!(tool, Some(Tool::Mysql | Tool::Pass)) && word.len() > 2 && word.starts_with("-p") && !word.starts_with("-port") && !word.starts_with("-pw") {
            // The password is written together with the option.
            if let Some(long) = (!after.starts_with(REMOVED)).then(|| to_space(rest)).filter(|long| !is_code(&rest[2..*long])) {
                out.push_str("-p");
                out.push_str(REMOVED);
                rest = &rest[long..];
                (near, before) = (None, String::new());
                continue;
            }
            None
        } else if kind == Some(Kind::Code) {
            let near_by = self::start(after, 120);
            let login = is_login_code(word, &before);
            near = Some(Near { kind: Kind::Code, words: 3, direct: true, linked: true, place: false, login }).filter(|_| sign.is_none());
            // A code has digits, so there is nothing to read without any.
            sign.or(spaced.then_some(0)).filter(|at| *at <= near_by.len() && digit(near_by))
                .and_then(|at| given(&Name { after: near_by, ..name() }, at, Kind::Code, false, false)).filter(|_| login || in_login(&out, after))
        } else if let Some(kind) = kind {
            let words = if kind == Kind::Password { 6 } else { 2 };
            near = Some(Near { kind, words, direct: true, linked: true, place: false, login: true }).filter(|_| sign.is_none());
            named |= matches!(before.as_str(), "name" | "key" | "variable") && kind != Kind::OtherKey;
            // "Pass: x" and "/pass:x", but not "TEST PASS: all of them".
            let alone = || sign.is_some_and(|at| line_of(self::start(after[at..].trim_start(), 200)).split_whitespace().count() == 1);
            let given_pass = sign.is_some() && word != "PASS" && (around == Some('/') || (title || first || user <= 2) && alone());
            let kind = if plain == "pass" && (equals || quoted || given_pass) { Kind::Password } else { kind };
            let option = spaced && (word.starts_with("--") && !after.trim_start().starts_with('-') || matches!(word, "-pw" | "-password"));
            let below = sign.filter(|_| !equals);
            if let Some(block) = below.and_then(|at| block_at(after, at, indent)) {
                Some(block)
            } else {
                lines = below.and_then(|at| list_at(after, at, kind));
                match sign {
                    Some(_) if lines.is_some() => None,
                    Some(at) => given(&name(), at, kind, false, false),
                    None if option => given(&Name { strict: false, prose: false, ..name() }, 0, kind, kind == Kind::Key, false),
                    None if kind == Kind::Password && spaced => next_word(&name(), word, &before, user, opens),
                    None => None,
                }
            }
        } else if named && matches!(plain.as_str(), "value" | "val" | "defaultvalue") && sign.is_some() {
            named = false;
            sign.and_then(|at| given(&name(), at, Kind::Password, true, false))
        } else if plain == "value" && sign.is_some_and(|at| after[at..].trim_start().starts_with(['"', '\'', '\\'])) {
            // {"value": "x", "name": "DB_PASSWORD"}
            sign.and_then(|at| given(&name(), at, Kind::Password, true, false)).filter(|(_, end)| {
                let next = self::start(&after[*end..], 80).trim_start_matches(|c: char| "\\\"', \n\t".contains(c));
                next.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("name"))
                    && next[4..].split(|c: char| !c.is_alphanumeric() && c != '_').find(|w| !w.is_empty())
                        .is_some_and(|w| matches!(kind_of(w, ""), Some(Kind::Password | Kind::Key)))
            })
        } else if let Some(kind) = lower.strip_suffix('s').filter(|_| sign.is_some() && !equals).and_then(|one| kind_of(one, "")).filter(|k| matches!(k, Kind::Password | Kind::Key)) {
            lines = sign.and_then(|at| list_at(after, at, kind));
            sign.filter(|at| lines.is_none() && after[*at..].trim_start().starts_with('[')).and_then(|at| given(&name(), at, Kind::Key, true, false))
        } else if sign.is_some() && (SPARE_CODES.contains(&plain.as_str()) || plain == "codes" && matches!(before.as_str(), "recovery" | "backup" | "spare")) {
            lines = sign.and_then(|at| list_at(after, at, Kind::Password));
            sign.filter(|_| lines.is_none()).and_then(|at| header_at(after, at, around, digit))
        } else if let Some(mut n) = near {
            // Only from the start of a word, and no further than a password can be long.
            let whole = around.is_some_and(|c| c.is_whitespace() || "\"'`|".contains(c));
            let size = rest.char_indices().take(200).find(|(_, c)| c.is_whitespace()).map(|(at, _)| at).or((rest.len() <= 200).then_some(rest.len()));
            let text = &rest[..size.filter(|_| whole).unwrap_or(0)];
            let link = n.linked && LINKS.contains(&lower.as_str()) || LINKS.contains(&before.as_str()) && NOW.contains(&lower.as_str()) && spaced;
            // A code is short, so nothing further away is read.
            let near_by = if n.kind == Kind::Code { self::start(after, 120) } else { after };
            let mut value = if link { Some(sign.unwrap_or(0)) } else { sign.filter(|_| n.place) }.filter(|at| *at <= near_by.len() && (n.kind != Kind::Code || digit(near_by)))
                .and_then(|at| given(&Name { after: near_by, ..name() }, at, n.kind, false, link))
                .filter(|_| n.login || in_login(&out, after) || about_login(word));
            if link && value.is_some_and(|(_, end)| {
                let next = self::start(&after[end..], 30);
                next.starts_with(' ') && next.split_whitespace().next().is_some_and(|w| ["att", "to", "that", "eftersom", "because"].contains(&w.to_lowercase().as_str()))
            }) {
                // "The password is important to change."
                (value, near) = (None, None);
            } else if value.is_none() {
                let odd = !link && is_odd(n.kind, text, n.direct);
                if link {
                    (n.linked, n.words) = (false, 4);
                } else if n.direct && !odd {
                    n.place = PLACES.contains(&lower.as_str());
                    n.linked = n.place || is_plain(word);
                }
                n.direct = false;
                n.words -= 1;
                near = Some(n).filter(|n| n.words > 0 && !word.ends_with(['.', '!']));
                if odd {
                    out.push_str(REMOVED);
                    rest = &rest[text.trim_end_matches(|c: char| "\"'`,;)}]>".contains(c)).len()..];
                    before.clear();
                    continue;
                }
            }
            value
        } else {
            None
        };
        out.push_str(word);
        if let Some((text, end)) = lines {
            out.push_str(&after[..sign.unwrap_or(0)]);
            out.push_str(&text);
            rest = &after[end..];
            (near, before) = (None, String::new());
        } else if let Some((start, end)) = found {
            out.push_str(&after[..start]);
            out.push_str(REMOVED);
            rest = &after[end..];
            (near, before) = (None, String::new());
        } else {
            rest = after;
            before = lower;
        }
    }
    out
}

/// Private keys span several lines. A text that only mentions how they begin is kept.
fn without_blocks(text: &str) -> String {
    const BEGIN: &str = "-----BEGIN";
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(BEGIN) {
        let (before, block) = rest.split_at(at);
        out.push_str(before);
        let first = line_of(start(block, 80));
        let Some(head) = first[10..].find("-----").map(|at| at + 15).filter(|_| first.contains("PRIVATE KEY")) else {
            out.push_str(BEGIN);
            rest = &block[BEGIN.len()..];
            continue;
        };
        let key = &block[head..];
        let own = &key[..key.find(BEGIN).unwrap_or(key.len())];
        let end = own.find("-----END").filter(|end| {
            let inside = own[..*end].trim_matches(' ').replace("\\n", "\n");
            (inside.contains('\n') || inside.split_whitespace().any(|w| run(w, "+/=") >= 20))
                && inside.split_whitespace().filter(|w| w.len() <= 12 && w.chars().all(char::is_alphabetic)).count() <= 12
        });
        let long = match end {
            Some(end) => own[end + 8..].find("-----").map_or(own.len(), |close| end + 8 + close + 5),
            None => key_lines(own),
        };
        out.push_str(if long > 0 { REMOVED } else { &block[..head] });
        rest = &key[long..];
    }
    out + rest
}

/// How long the lines of a key without an end are. Ordinary text after it is not part of it.
fn key_lines(text: &str) -> usize {
    let (mut long, mut at, mut head) = (0, 0, false);
    loop {
        let mut breaks = 0;
        while let Some(size) = ["\\n", "\n", " ", "\t", "\r", ">"].iter().find(|s| text[at..].starts_with(**s)).map(|s| s.len()) {
            if text[at..at + size].ends_with('n') || text[at..].starts_with('\n') { breaks += 1; }
            at += size;
        }
        let line = line_of(start(&text[at..], 100));
        // Proc-Type: 4,ENCRYPTED
        if breaks > 0 && line.find(": ").is_some_and(|colon| (1..20).contains(&colon) && line[..colon].chars().all(|c| c.is_ascii_alphabetic() || c == '-')) {
            at += line.len();
            (long, head) = (at, true);
            continue;
        }
        let size = run(&text[at..], "+/=");
        if breaks > 1 && !head || size == 0 || breaks == 0 && size < 20 { return long; }
        at += size;
        (long, head) = (at, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_passwords_are_removed_and_ordinary_text_stays() {
        for (text, secret) in [
            ("password: hunter2 and more", "hunter2"),
            ("Lösenordet är sommarkatt", "sommarkatt"),
            ("DEEPSEEK_API_KEY=abc123def456", "abc123def456"),
            ("{\"apiKey\": \"abc123def456\"}", "abc123def456"),
            ("the api key is abc123def456", "abc123def456"),
            ("curl -H 'Authorization: Bearer abc.def.123456'", "abc.def.123456"),
            ("run --password hunter2", "hunter2"),
            ("use sk-fixture-abcdef123456.", "sk-fixture"),
            ("https://github.com/x?t=ghp_fixtureabcdef1234", "ghp_fixture"),
            ("postgres://admin:hunter2@db.example/app", "hunter2"),
            ("value AbCdEfGh1234567890IjKlMnOp", "AbCdEfGh"),
            ("-----BE\x47IN RSA PRIVATE KEY-----\nMIIfixture\n-----END RSA PRIVATE KEY----- after", "MIIfixture"),
            ("-----BE\x47IN PRIVATE KEY-----\nMIIfixture without an end", "MIIfixture"),
        ] {
            let clean = redact(text);
            assert!(!clean.contains(secret) && clean.contains(REMOVED), "{text} became {clean}");
        }
        for text in ["Never print an API key", "Skriv aldrig lösenord i loggen", "Use tokens from the design system", "The token is stored in the vault",
            "See R:\\Work\\app\\main.rs:120 and commit f324077", "Run 1f0e9c2a-2f5b-4d3e-8a77-0c1d2e3f4a5b again", "https://example.com:8080/a@b", "åäö — 日本語 🙂"] {
            assert_eq!(redact(text), text);
        }
        assert!(redact("-----BE\x47IN RSA PRIVATE KEY-----\nx\n-----END RSA PRIVATE KEY----- after").ends_with(" after"));
    }

    /// Every value here is made up. The whole result is compared, so that no part of a value can stay.
    #[test]
    fn the_whole_value_goes_and_the_text_around_it_stays() {
        let mut wrong = Vec::new();
        for (text, clean) in [
            ("password: P@ssw0rd!2024 ok", "password: [removed] ok"),
            ("lösenord: Sommar#2024katt", "lösenord: [removed]"),
            ("Password: \"a b\", then", "Password: \"[removed]\", then"),
            ("{\"password\":\"a, b/c\",\"user\":\"bo\"}", "{\"password\":\"[removed]\",\"user\":\"bo\"}"),
            ("{\\\"password\\\":\\\"a/b c\\\",\\\"user\\\":1}", "{\\\"password\\\":\\\"[removed]\\\",\\\"user\\\":1}"),
            ("password='it\\'s x' end", "password='[removed]' end"),
            ("password: \"no end here\nnext", "password: \"[removed]\nnext"),
            ("Lösenord:\nsommarkatt\nhej", "Lösenord:\n[removed]\nhej"),
            ("**Password:** `a@b`", "**Password:** `[removed]`"),
            ("password (admin): hunter2", "password (admin): [removed]"),
            ("<password>a/b</password>", "<password>[removed]</password>"),
            ("aws_secret_access_key = fixtureA1/fixtureB2+c\nx", "aws_secret_access_key = [removed]\nx"),
            ("DB_PASS=a/b\nDB_USER=bo", "DB_PASS=[removed]\nDB_USER=bo"),
            ("DB_PASS=\nDB_USER=bo", "DB_PASS=\nDB_USER=bo"),
            ("spring.datasource.password=a#b", "spring.datasource.password=[removed]"),
            ("redis://:pw@h/0", "redis://:[removed]@h/0"),
            ("postgres://a:p@ss@h/db", "postgres://a:[removed]@h/db"),
            ("(mysql://a:p/w#1@h:3306/db)", "(mysql://a:[removed]@h:3306/db)"),
            ("https:\x2f/bo:a:b@example.com/x@y", "https:\x2f/bo:[removed]@example.com/x@y"),
            ("https://bo:p/w@example.com", "https:\x2f/bo:[removed]@example.com"),
            ("https://fixture1234567@example.com/x", "https://[removed]@example.com/x"),
            ("curl -H \"Authorization: Basic Zml4OnR1cmU=\" x", "curl -H \"Authorization: [removed]\" x"),
            ("Authorization: Digest username=\"bo\"", "Authorization: [removed]"),
            ("sent Basic Zml4dHVyZTE= to it", "sent Basic [removed] to it"),
            ("curl -u bo:hunter2 x", "curl -u bo:[removed] x"),
            ("AccountName=bo;AccountKey=Zml4/dHVy+ZTE=;EndpointSuffix=x", "AccountName=bo;AccountKey=[removed]"),
            ("key SG.fixture-abc.def_123 end", "key [removed] end"),
            ("GOCSPX-fixture-one-two", "[removed]"),
            ("lösenord hunter2", "lösenord [removed]"),
            ("| lösenord | hunter2 |", "| lösenord | [removed] |"),
            ("Byt lösenord till Sommar2024!", "Byt lösenord till [removed]"),
            ("Lösenordet till routern i hallen är sommarkatt", "Lösenordet till routern i hallen är [removed]"),
            ("Password for admin: hunter2", "Password for admin: [removed]"),
            ("The password is now hunter2.", "The password is now [removed]"),
            ("-----BE\x47IN OPENSSH PRIVATE KEY-----\\nabc\\n-----END OPENSSH PRIVATE KEY-----\\n", "[removed]\\n"),
            ("-----BE\x47IN PGP PRIVATE KEY BLOCK-----\n\nabc\n-----END PGP PRIVATE KEY BLOCK----- x", "[removed] x"),
            ("kod aB3dE/fGh5iJkLmN7oPqR+sTuVwXyZ0123456789aBcD= x", "kod [removed] x"),
            ("password: [removed] and \"token\": \"[removed]\"", "password: [removed] and \"token\": \"[removed]\""),
            ("Cookie: sid=abc; theme=dark; auth=hemlig1", "Cookie: [removed]"),
            ("curl -H 'Cookie: a=b; c=hemlig' x", "curl -H 'Cookie: [removed]' x"),
            ("Set-Cookie: sid=abc; Path=/; HttpOnly\nDate: x", "Set-Cookie: [removed]\nDate: x"),
            ("{\"cookie\":\"a=b; c=d\",\"n\":1}", "{\"cookie\":\"[removed]\",\"n\":1}"),
            ("curl --cookie \"a=b; c=d\" x", "curl --cookie \"[removed]\" x"),
            ("JWT_SECRET=mysupersecret", "JWT_SECRET=[removed]"),
            ("{\"client_secret\":\"abcdefghij\",\"pass\":\"sommarkatt\"}", "{\"client_secret\":\"[removed]\",\"pass\":\"[removed]\"}"),
            ("api_key: abcdefghijkl", "api_key: [removed]"),
            ("  token: abcdefghijkl\nx", "  token: [removed]\nx"),
            ("STRIPE_KEY=abcdefghijkl", "STRIPE_KEY=[removed]"),
            ("password: |\n  hemligt ord\n  mer\nuser: bo", "password: |\n  [removed]\nuser: bo"),
            ("db:\n  password: >-\n    hemligt\n  user: bo", "db:\n  password: >-\n    [removed]\n  user: bo"),
            ("passwords:\n  - sommarkatt\n  - \"a b\"\nuser: bo", "passwords:\n  - [removed]\n  - [removed]\nuser: bo"),
            ("api_keys: [\"abcdefghij\", \"klmnopqrst\"]", "api_keys: [[removed]]"),
            ("password: \"first\nsecond\", x", "password: \"[removed]\", x"),
            ("mysql -u root -pSommar#1 db", "mysql -u root -p[removed] db"),
            ("mysql -u root -p'a b' db", "mysql -u root -p'[removed]' db"),
            ("sshpass -p sommarkatt ssh bo@h", "sshpass -p [removed] ssh bo@h"),
            ("docker login -u bo -p sommarkatt x.io", "docker login -u bo -p [removed] x.io"),
            ("curl -u a:b https://h", "curl -u a:[removed] https://h"),
            ("curl -u 'a:b c' https://h", "curl -u 'a:[removed]' https://h"),
            ("curl --user=a:b https://h", "curl --user=a:[removed] https://h"),
            ("redis-cli -a sommarkatt ping", "redis-cli -a [removed] ping"),
            ("{\"name\":\"DB_PASSWORD\",\"value\":\"abc\"},{\"name\":\"A\",\"value\":\"abc\"}", "{\"name\":\"DB_PASSWORD\",\"value\":\"[removed]\"},{\"name\":\"A\",\"value\":\"abc\"}"),
            ("{\"value\":\"abc\",\"name\":\"DB_PASSWORD\"}", "{\"value\":\"[removed]\",\"name\":\"DB_PASSWORD\"}"),
            ("- name: DB_PASSWORD\n  value: sommarkatt\n", "- name: DB_PASSWORD\n  value: [removed]\n"),
            ("passphrase: the quick brown katt", "passphrase: [removed]"),
            ("Lösenord: sommar katt hund", "Lösenord: [removed]"),
            ("Lösenord: sommar katt, användare: bo", "Lösenord: [removed], användare: bo"),
            ("Lösenord: sommarkatt Användare: bo", "Lösenord: [removed] Användare: bo"),
            ("Logga in med lösenord sommarkatt.", "Logga in med lösenord [removed]."),
            ("lösenord sommarkatt", "lösenord [removed]"),
            ("lösenord sommarkatt för routern", "lösenord [removed] för routern"),
            ("username bo password sommarkatt", "username bo password [removed]"),
            ("lösenordet jag använder heter sommarkatt", "lösenordet jag använder heter [removed]"),
            ("PIN: 4821", "PIN: [removed]"),
            ("Logga in, koden är 4821.", "Logga in, koden är [removed]."),
            ("koden är 482 193 när du loggar in", "koden är [removed] när du loggar in"),
            ("Verifieringskod: 482193", "Verifieringskod: [removed]"),
            ("bot 123456789:AAfixture-abcdefghijklmnopqrstuvw_12 x", "bot [removed] x"),
            ("https://api.example/bot123456789:AAfixture-abcdefghijklmnopqrstuvw_12/send", "https://api.example/[removed]/send"),
            ("bo:$apr1$fixture1$abcDEFabc./x", "bo:[removed]"),
            ("sk_live_abcdefghijkl", "[removed]"),
            ("Look for -----BE\x47IN PRIVATE KEY----- in the files, then go on.\n\nMore text.", "Look for -----BE\x47IN PRIVATE KEY----- in the files, then go on.\n\nMore text."),
            ("-----BE\x47IN PRIVATE KEY-----\nMIIfixture\nabcd12==\n\nMer text här.", "[removed]\n\nMer text här."),
            ("password = \"correct\"", "password = \"[removed]\""),
            ("PASS=$ecret1", "PASS=[removed]"),
            ("'password' => 'abc'", "'password' => '[removed]'"),
            ("curl -b \"sid=abc; t=1\" https://h", "curl -b \"[removed]\" https://h"),
            ("X-Api-Key: abcdefghij", "X-Api-Key: [removed]"),
            ("machine h login bo password sommarkatt", "machine h login bo password [removed]"),
            ("Lösenord = sommar katt hund", "Lösenord = [removed]"),
            ("Lösenordet är sommar katt hund.", "Lösenordet är [removed]."),
            ("mitt lösen är sommarkatt och jag heter bo", "mitt lösen är [removed] och jag heter bo"),
            ("Pinkod 482 193", "Pinkod [removed]"),
            ("https://h/?token=abcdefgh&x=1", "https://h/?token=[removed]"),
            ("mysqldump -h x -psommarkatt db > f", "mysqldump -h x -p[removed] db > f"),
            ("Passphrase: \"a b\"", "Passphrase: \"[removed]\""),
            ("env:\n  - name: API_TOKEN\n    value: \"abcdefgh\"", "env:\n  - name: API_TOKEN\n    value: \"[removed]\""),
            ("Lösenorden:\n- sommarkatt\n- vinterhund\n\nTack", "Lösenorden:\n- [removed]\n- [removed]\n\nTack"),
            ("Lösenordet är: sommarkatt", "Lösenordet är: [removed]"),
            ("The password is: sommarkatt", "The password is: [removed]"),
            ("Mitt lösenord är nu sommarkatt", "Mitt lösenord är nu [removed]"),
            ("| Lösenord | sommarkatt |", "| Lösenord | [removed] |"),
            ("Lösenord - sommarkatt", "Lösenord - [removed]"),
            ("WiFi lösenord – sommarkatt\nhej", "WiFi lösenord – [removed]\nhej"),
            ("Password -> sommarkatt", "Password -> [removed]"),
            ("Kod till larmet: 4821", "Kod till larmet: [removed]"),
            ("Larmkod: 4821", "Larmkod: [removed]"),
            ("Dörrkoden är 4821", "Dörrkoden är [removed]"),
            ("User: bo Pass: sommarkatt", "User: bo Pass: [removed]"),
            ("Pass: sommarkatt", "Pass: [removed]"),
            ("cmdkey /add:h /user:bo /pass:sommarkatt", "cmdkey /add:h /user:bo /pass:[removed]"),
            ("Lösenord: Sommar2024 katt hund", "Lösenord: [removed]"),
            ("Password: correct horse battery staple", "Password: [removed]"),
            ("Password: long live the king", "Password: [removed]"),
            ("Recovery codes: 4821-9921, 1234-5678\nx", "Recovery codes: [removed]\nx"),
            ("Backup codes:\n- 48219921\n- ab12-cd34\nx", "Backup codes:\n- [removed]\n- [removed]\nx"),
            ("Recovery phrase: 1. witch 2. collapse", "Recovery phrase: [removed]"),
            ("Seed phrase:\n1. witch\n2. collapse\nThen go on", "Seed phrase:\n[removed]\nThen go on"),
        ] {
            for from in [text, clean] {
                let now = redact(from);
                if now != clean { wrong.push(format!("{from:?}\n  became {now:?}")); }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(redact("password: |\r\n  hemligt ord\r\nuser: bo"), "password: |\n  [removed]\nuser: bo");
        assert_eq!(redact("passwords:\r\n  - sommarkatt\r\n  - vinterhund"), "passwords:\n  - [removed]\n  - [removed]");
    }

    #[test]
    fn sentences_about_passwords_and_ordinary_code_stay_readable() {
        for text in [
            "The password is stored in the vault", "Lösenordet är fel, försök igen", "The password is not required here", "Password: required",
            "Glömt lösenord? Skicka en länk.", "Lägg till ett fält för lösenord och e-post.", "The password page is slow", "password reset-flow works",
            "Bytte lösenordet i går. Kör version 2.0.13 nu.", "Use password hashing with argon2id", "the password sha256 hash", "Fix the --password flag",
            "Basic authentication is on", "The bearer of this letter", "token count: 12", "Hash::make($x), Password::min(8)",
            "See docs/password/reset2.md and auth2.rs", "ssh://git@example.com:22/repo@v1", "git@example.com:bo/repo.git", "docker run -u 1000:1000 x",
            "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----", "commit 0123456789abcdef0123456789abcdef01234567",
            "crates/jarvis-core/src/claude_import/redact.rs and C\x3a/Users/Bo/AppData/Local/Temp/anton-2026/file", "a: b, c = d; e",
            "npm_config_registry", "Set npm_config_registry and pk_user_id_2024 in it", "sk_buff_head_init", "password = req.body.password",
            "const password = req.body.password;", "password: varchar(255)", "password VARCHAR(255) NOT NULL", "Lösenordet är viktigt att byta",
            "The password is important to change", "password: Option<String>,", "password: string;", "{\"password\": {\"type\": \"string\"}}",
            "token = getToken()", "api_key = os.environ[\"API_KEY\"]", "secret: process.env.JWT_SECRET", "DB_PASSWORD=${DB_PASSWORD}",
            "DB_PASSWORD=$DB_PASSWORD", "password: <password>", "api_key = os.getenv(\"API_KEY\")",
            "R:/Work/Reports/SalesReport2024FinalVersionQ3/SummaryOfTheYear2025Part12.pdf",
            "https://docs.google.com/document/d/1AbCdEfGh2345IjKlMnOpQrStUvWxYz67890abcdEF/edit",
            "See /docs/Architecture2024/MessageQueue3Design/DecisionRecord0012.md", "docker run -p 8080:80 -u 1000:1000 x",
            "mkdir -p src/app && mysql -p", "mysql -u root -p db", "mysql --port 3306", "felkoden är 4821", "HTTP code: 4040",
            "The code is 1234 lines", "Pin the version: 1234", "GPIO pin: 13", "Cookie: required", "Lösenord saknas",
            "Nytt lösenord skickas till kunden", "Lösenord krävs för routern", "Lösenord: minst åtta tecken och en siffra",
            "Password: must be 8 characters long", "primary_key: user_id", "sort_key=created_at", "credentials: \"include\"", "token count: 123456",
            "max_tokens: 4096", "tokens: 12345678", "user password reset", "Add a password field.", "Tryck på knappen Glömt lösenord.",
            "The secret to good soup is time", "Nyckeln är att börja i tid", "The password is used by the app", "TEST PASS: original run",
            "let token = super::issue(&run.id)", "token == self.token)", "let t = Bearer; the basic Plan", "{\"a\":{\"value\":\"abc\"}}",
            "value: 12, name: bo", "Lösenordet är enkelt att gissa", "Set-Cookie: must be HttpOnly",
            "-----BE\x47IN PRIVATE KEY----- and -----END PRIVATE KEY----- mark where a key begins and ends in the file",
            "file:///R:/work/node_modules/@types/x", "docker run -v $(pwd):/app x", "docker run -v $PWD:/app -v ${PWD}:/b x", "Byt lösenord direkt.",
            "The password is hardcoded in config.py", "Lösenordet är hårdkodat i koden", "  token: CancellationToken,", "Logga in igen. Error code: 5001",
            "Lösenord - minst tolv tecken", "Password: is stored in the vault", "First pass: refactor", "Koder: 4821", "The password is now stored in the vault",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn a_long_text_without_spaces_takes_no_longer_than_its_length() {
        let mut slow = Vec::new();
        for part in ["x", "a/", "a:", "a://", "://", "password/", "password,", "token=a;", "\"", "@", "aB3/", "=", "<a>", "-----BEGIN", "password: \"", "is ", "é", "password\"a\"", "password is/", "lösenord/", "-u a:", "basic ",
            "password=$(", "pin:", "cookie:", "cookie=", "--user=", "curl -u", "mysql -p$(", "passwords:", "value=", "value:'", "pk_a/", "12345678:", "-----BE\x47IN PRIVATE KEY-----", "-----BE\x47IN PRIVATE KEY-----\n", "password: |\n", "password: |\n  ", "tokens:\n- a\n", "password: a ", "lösenord a", "authorization:", "kod ", "password: [", ":///", "value:\"a", "--cookie ", "name:token:", "password:a:", "kod(", "login kod ", "{\"value\":\"a\",", "a@", "password: ${", "lösenordet är ", "user a password ", "secrets: [", "password (a ", "kod/är/", "pin/is/", "password/is/", "mysql ", "-pa[removed]", "password - ", "\nPassword: a1 ", "Password: long ", "\n1. a", "seed phrase: 1. a\n", "is now ", "recovery codes: "] {
            // Small first, so that a rule that reads too far stops here and not after an hour.
            let mut before = f32::INFINITY;
            for size in [1 << 14, 1 << 16, 1 << 18, 1 << 20] {
                // The rest of these only counts after a command.
                let text = if part.starts_with("-p") { "mysql " } else { "" }.to_owned() + &part.repeat(size / part.len());
                let start = std::time::Instant::now();
                assert!(!redact(&text).is_empty());
                // Four times the text takes four times as long. A rule that reads too far takes sixteen times as long,
                // so there is room for a busy computer here.
                let took = start.elapsed().as_secs_f32();
                if took > 60.0 || took > 6.0 && took > 8.0 * before {
                    slow.push(format!("{part:?} took {took} s for {size} bytes, and {before} s for a quarter of it"));
                    break;
                }
                before = took;
            }
        }
        assert!(slow.is_empty(), "{slow:?}");
    }
}
