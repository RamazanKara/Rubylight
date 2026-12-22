//! The accounts Steam remembers on this PC (`config/loginusers.vdf`), and choosing the one it
//! signs in with at its next start, the way Steam's own account list does.
//!
//! The file holds names and flags. Passwords and sign-in tokens are in other files, which nothing
//! here names or opens. The chosen account carries `AutoLogin "1"` in current clients and
//! `MostRecent "1"` in earlier ones; [`choose`] moves those flags and leaves every other byte of
//! the file as it was. A file this cannot read completely is refused, never guessed at.
use std::ops::Range;

pub mod switch;

/// The SteamID64 of account number 0 of a person's account; the number is what is above it.
const FIRST_ID: u64 = 76_561_197_960_265_728;
/// The most accounts read. Steam lists a handful.
const MAX_ACCOUNTS: usize = 256;
/// The longest name shown.
const NAME_CHARS: usize = 64;
/// The flags that mark the account Steam signs in with, by client version.
const CHOSEN: [&str; 2] = ["AutoLogin", "MostRecent"];
/// Earlier clients sign in without asking only with this flag too.
const ALLOWED: &str = "AllowAutoLogin";

/// A SteamID64 of a person's account, or none for any other text.
pub fn parse_id(text: &str) -> Option<u64> {
    let id: u64 = text.trim().parse().ok()?;
    (id > FIRST_ID && id - FIRST_ID <= u64::from(u32::MAX)).then_some(id)
}

/// What `steam_account` says for a device or game that leaves Steam as it is where the PC or the
/// device has an account set. An empty value inherits.
pub const NONE: &str = "none";
/// What an account's SteamID64 follows in `steam_account`. The console reads a value of digits as
/// a number, and rounds one this long to another account's.
const PREFIX: &str = "steam:";

/// `id` as `steam_account` stores it.
pub fn setting(id: u64) -> String {
    format!("{PREFIX}{id}")
}

/// The account `steam_account` names, if any.
pub fn parse_setting(value: &str) -> Option<u64> {
    let value = value.trim().trim_matches('"').trim();
    parse_id(value.strip_prefix(PREFIX)?)
}

/// Whether `value` is one `steam_account` takes: [`setting`], [`NONE`] or nothing.
pub fn check_setting(value: &str) -> Result<(), &'static str> {
    let plain = value.trim().trim_matches('"').trim();
    if plain.is_empty() || plain == NONE || parse_setting(value).is_some() {
        Ok(())
    } else {
        Err("steam_account must be an account from the list, none or empty")
    }
}

/// The account number Steam reports for `id` while it is signed in.
pub fn number(id: u64) -> u32 {
    (id.saturating_sub(FIRST_ID)) as u32
}

/// An account Steam remembers. `Debug` leaves the names out, so none reaches a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub id: u64,
    /// The name used to sign in, which Steam's automatic sign-in goes by.
    pub login: String,
    /// The name friends see.
    pub name: String,
    /// Whether Steam can sign in without asking for the password.
    pub remembered: bool,
    /// Whether the list marks it as the one Steam signs in with next.
    pub chosen: bool,
    /// When Steam was last signed in to it, as the list says it; empty when it does not.
    pub last: String,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("remembered", &self.remembered)
            .finish_non_exhaustive()
    }
}

/// The account list is cut off, malformed or no account list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damaged;

/// The accounts in the text of `loginusers.vdf`, in the file's order.
pub fn accounts(text: &str) -> Result<Vec<Account>, Damaged> {
    Ok(rows(text)?
        .into_iter()
        .filter_map(|row| {
            let login = row.value("AccountName")?.trim().to_owned();
            // The login name goes into a registry value: one that could not be a name is no account.
            if login.is_empty() || login.chars().any(char::is_control) {
                return None;
            }
            let name: String = row
                .value("PersonaName")
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(NAME_CHARS)
                .collect();
            Some(Account {
                id: row.id,
                name: match name.trim() {
                    "" => login.clone(),
                    name => name.to_owned(),
                },
                login,
                remembered: row.value("RememberPassword") == Some("1"),
                chosen: CHOSEN.iter().any(|flag| row.value(flag) == Some("1")),
                last: row.value("Timestamp").unwrap_or("").to_owned(),
            })
        })
        .collect())
}

/// `text` with `id` as the account Steam signs in with, or none. Only the flags of the choice
/// change.
pub fn choose(text: &str, id: Option<u64>) -> Result<String, Damaged> {
    let rows = rows(text)?;
    if id.is_some_and(|id| !rows.iter().any(|row| row.id == id)) {
        return Err(Damaged);
    }
    // A client writes one of the two flags. The chosen account gets the one this file uses.
    let used: Vec<&str> = CHOSEN
        .into_iter()
        .filter(|flag| rows.iter().any(|row| row.field(flag).is_some()))
        .collect();
    let mut edits: Vec<(Range<usize>, String)> = vec![];
    for row in &rows {
        let chosen = Some(row.id) == id;
        for flag in &used {
            match row.field(flag) {
                Some(field) => {
                    let wanted = if chosen { "1" } else { "0" };
                    if field.text != wanted {
                        edits.push((field.at.clone(), wanted.into()));
                    }
                }
                None if chosen => edits.push((
                    row.end..row.end,
                    format!("\t\"{flag}\"\t\t\"1\"{}\t", line_end(text)),
                )),
                None => {}
            }
        }
        if chosen
            && let Some(field) = row.field(ALLOWED)
            && field.text != "1"
        {
            edits.push((field.at.clone(), "1".into()));
        }
    }
    edits.sort_by_key(|(at, _)| at.start);
    let mut out = String::with_capacity(text.len() + 32);
    let mut from = 0;
    for (at, new) in edits {
        out.push_str(&text[from..at.start]);
        out.push_str(&new);
        from = at.end;
    }
    out.push_str(&text[from..]);
    Ok(out)
}

fn line_end(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

struct Field {
    key: String,
    text: String,
    /// Where the value is in the file, without its quotes.
    at: Range<usize>,
}
struct Row {
    id: u64,
    fields: Vec<Field>,
    /// Where the row's closing brace is.
    end: usize,
}
impl Row {
    fn field(&self, key: &str) -> Option<&Field> {
        self.fields
            .iter()
            .find(|field| field.key.eq_ignore_ascii_case(key))
    }
    fn value(&self, key: &str) -> Option<&str> {
        self.field(key).map(|field| field.text.as_str())
    }
}

enum Token {
    Text(String, Range<usize>),
    Open,
    Close(usize),
}

/// The next token from `at` on, or none at the end of the file. Steam quotes every text in this
/// file, so anything else is damage.
fn token(text: &str, at: &mut usize) -> Result<Option<Token>, Damaged> {
    let bytes = text.as_bytes();
    loop {
        match bytes.get(*at) {
            None => return Ok(None),
            Some(c) if c.is_ascii_whitespace() => *at += 1,
            Some(b'/') if bytes.get(*at + 1) == Some(&b'/') => {
                while bytes.get(*at).is_some_and(|c| *c != b'\n') {
                    *at += 1;
                }
            }
            Some(b'{') => {
                *at += 1;
                return Ok(Some(Token::Open));
            }
            Some(b'}') => {
                *at += 1;
                return Ok(Some(Token::Close(*at - 1)));
            }
            Some(b'"') => break,
            Some(_) => return Err(Damaged),
        }
    }
    let start = *at + 1;
    let mut out = String::new();
    let mut chars = text[start..].char_indices();
    while let Some((offset, c)) = chars.next() {
        match c {
            '"' => {
                let end = start + offset;
                *at = end + 1;
                return Ok(Some(Token::Text(out, start..end)));
            }
            '\\' => match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, other)) => out.push(other),
                None => return Err(Damaged),
            },
            // A quote that is missing swallows the next lines.
            '\n' | '\r' | '\0' => return Err(Damaged),
            c => out.push(c),
        }
    }
    Err(Damaged)
}

fn rows(text: &str) -> Result<Vec<Row>, Damaged> {
    let text_start = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut at = text_start;
    match token(text, &mut at)? {
        Some(Token::Text(name, _)) if name.eq_ignore_ascii_case("users") => {}
        _ => return Err(Damaged),
    }
    if !matches!(token(text, &mut at)?, Some(Token::Open)) {
        return Err(Damaged);
    }
    let mut rows: Vec<Row> = vec![];
    loop {
        match token(text, &mut at)? {
            Some(Token::Close(_)) => break,
            Some(Token::Text(id, _)) => {
                if !matches!(token(text, &mut at)?, Some(Token::Open)) {
                    return Err(Damaged);
                }
                let (fields, end) = fields(text, &mut at)?;
                // A row that is no person's account stays in the file and is not offered.
                if let Some(id) = parse_id(&id) {
                    if rows.len() == MAX_ACCOUNTS || rows.iter().any(|row| row.id == id) {
                        return Err(Damaged);
                    }
                    rows.push(Row { id, fields, end });
                }
            }
            _ => return Err(Damaged),
        }
    }
    match token(text, &mut at)? {
        None => Ok(rows),
        Some(_) => Err(Damaged),
    }
}

/// A row's fields up to its closing brace, and where that is. Steam nests nothing in a row.
fn fields(text: &str, at: &mut usize) -> Result<(Vec<Field>, usize), Damaged> {
    let mut fields = vec![];
    loop {
        match token(text, at)? {
            Some(Token::Close(end)) => return Ok((fields, end)),
            Some(Token::Text(key, _)) => match token(text, at)? {
                Some(Token::Text(value, at)) => fields.push(Field {
                    key,
                    text: value,
                    at,
                }),
                _ => return Err(Damaged),
            },
            _ => return Err(Damaged),
        }
    }
}

#[cfg(test)]
mod tests;
