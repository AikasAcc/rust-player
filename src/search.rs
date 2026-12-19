//! A foobar-style query language for searching playlists and for smart
//! playlists (autoplaylists).
//!
//! The simple search keeps working as before: plain words are ANDed and
//! match any indexed field or the file path; `title:`, `artist:`, `album:`,
//! `albumartist:`, `genre:`, `year:`, `path:`, `file:` and `missing:` filter
//! one field; quoted phrases, `OR`, `NOT` and a leading `-` work too.
//!
//! On top of that come foobar's conditions, written with upper-case
//! keywords so a normal search never triggers them by accident:
//! `artist HAS beatles`, `%album artist% IS abba`, `year GREATER 1965`,
//! `length LESS 3:00`, `date AFTER 1970`, `genre MISSING`,
//! `playcount PRESENT`, `last_played DURING LAST 2 WEEKS`, brackets, and a
//! final `SORT BY artist` or `SORT DESCENDING BY playcount`. This is pure
//! UI logic; no decoder or audio code is involved.

use crate::library::TrackInfo;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Any,
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    Path,
    Filename,
    Missing,
    Disc,
    Number,
    Length,
    PlayCount,
    FirstPlayed,
    LastPlayed,
    Added,
    Rating,
    /// A field Rust Player does not know (yet); it is always missing.
    Unknown,
}

impl Field {
    /// A field name in a condition: `artist`, `%album artist%`, `play_count`.
    fn named(name: &str) -> Self {
        let name: String = name
            .trim_matches('%')
            .chars()
            .filter(|character| !matches!(character, ' ' | '_' | '-'))
            .flat_map(char::to_lowercase)
            .collect();
        match name.as_str() {
            "*" | "any" => Self::Any,
            "title" => Self::Title,
            "artist" => Self::Artist,
            "album" => Self::Album,
            "albumartist" => Self::AlbumArtist,
            "genre" => Self::Genre,
            "year" | "date" => Self::Year,
            "path" => Self::Path,
            "file" | "filename" => Self::Filename,
            "disc" | "discnumber" => Self::Disc,
            "track" | "tracknumber" => Self::Number,
            "length" | "lengthseconds" | "duration" => Self::Length,
            "playcount" | "plays" => Self::PlayCount,
            "firstplayed" => Self::FirstPlayed,
            "lastplayed" => Self::LastPlayed,
            "added" | "dateadded" => Self::Added,
            "rating" => Self::Rating,
            _ => Self::Unknown,
        }
    }

    fn uses_stats(self) -> bool {
        matches!(
            self,
            Self::PlayCount | Self::FirstPlayed | Self::LastPlayed | Self::Added | Self::Rating
        )
    }

    fn is_time(self) -> bool {
        matches!(self, Self::FirstPlayed | Self::LastPlayed | Self::Added)
    }
}

/// Play statistics and rating of one track, from the listening history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub plays: u64,
    /// Unix seconds; 0 when unknown.
    pub first: u64,
    pub last: u64,
    pub added: u64,
    /// The rating given in Rust Player; see `listening::Song::rating`.
    pub rating: Option<u8>,
}

/// One row as a query sees it.
#[derive(Clone, Copy)]
pub struct Item<'a> {
    /// `None` for rows whose metadata has not been indexed yet; those are
    /// still searchable by path and file name.
    pub track: Option<&'a TrackInfo>,
    pub path: &'a Path,
    pub stats: Stats,
}

#[derive(Clone, Debug, PartialEq)]
enum Value<'a> {
    Text(Cow<'a, str>),
    Number(f64),
    Missing,
}

fn text(value: &str) -> Value<'_> {
    if value.trim().is_empty() {
        Value::Missing
    } else {
        Value::Text(Cow::Borrowed(value))
    }
}

fn number(value: Option<f64>) -> Value<'static> {
    value.map_or(Value::Missing, Value::Number)
}

impl Item<'_> {
    fn value(&self, field: Field) -> Value<'_> {
        let track = self.track;
        let string = |get: fn(&TrackInfo) -> &str| track.map_or(Value::Missing, |t| text(get(t)));
        match field {
            Field::Title => string(|t| &t.title),
            Field::Artist => string(|t| &t.artist),
            Field::Album => string(|t| &t.album),
            Field::AlbumArtist => string(|t| &t.album_artist),
            Field::Genre => string(|t| &t.genre),
            Field::Year => number(track.and_then(|t| t.year).map(f64::from)),
            Field::Disc => number(track.and_then(|t| t.disc).map(f64::from)),
            Field::Number => number(track.and_then(|t| t.number).map(f64::from)),
            Field::Length => number(track.and_then(|t| t.duration).map(|d| d.as_secs_f64())),
            Field::Path | Field::Any => Value::Text(self.path.to_string_lossy()),
            Field::Filename => self
                .path
                .file_name()
                .map_or(Value::Missing, |name| Value::Text(name.to_string_lossy())),
            Field::Missing => {
                Value::Text(Cow::Borrowed(if track.is_some_and(|track| track.missing) {
                    "true"
                } else {
                    "false"
                }))
            }
            Field::PlayCount => Value::Number(self.stats.plays as f64),
            Field::FirstPlayed => number((self.stats.first > 0).then_some(self.stats.first as f64)),
            Field::LastPlayed => number((self.stats.last > 0).then_some(self.stats.last as f64)),
            Field::Added => number((self.stats.added > 0).then_some(self.stats.added as f64)),
            Field::Rating => number(
                crate::listening::effective_rating(self.stats.rating, track.and_then(|t| t.rating))
                    .map(f64::from),
            ),
            Field::Unknown => Value::Missing,
        }
    }

    /// The text fields `* HAS` and `* IS` look at.
    fn texts(&self) -> Vec<Value<'_>> {
        [
            Field::Title,
            Field::Artist,
            Field::Album,
            Field::AlbumArtist,
            Field::Genre,
            Field::Year,
            Field::Path,
        ]
        .into_iter()
        .map(|field| self.value(field))
        .collect()
    }
}

fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.to_lowercase()),
        Value::Number(number) if number.fract() == 0.0 => Some(format!("{number:.0}")),
        Value::Number(number) => Some(number.to_string()),
        Value::Missing => None,
    }
}

fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => Some(*number),
        Value::Text(text) => parse_number(text),
        Value::Missing => None,
    }
}

/// `42`, `3.5`, `3:30` (minutes:seconds) or `1:02:03`; a date such as
/// `1965-08-06` gives its year.
fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.contains(':') {
        let mut total = 0.0;
        for part in text.split(':') {
            total = total * 60.0 + part.trim().parse::<f64>().ok()?;
        }
        return Some(total);
    }
    if let Ok(number) = text.parse() {
        return Some(number);
    }
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Days since 1970-01-01 for a date in the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let month = (month + 9) % 12;
    let of_year = (153 * month + 2) / 5 + day - 1;
    let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_era_days - 719_468
}

/// The span of `2024`, `2024-05` or `2024-05-01` in Unix seconds (UTC),
/// as start and end (exclusive).
fn parse_date(text: &str) -> Option<(f64, f64)> {
    let parts: Vec<i64> = text
        .trim()
        .split(['-', '/', '.'])
        .map(|part| part.trim().parse().ok())
        .collect::<Option<_>>()?;
    let day = 86_400.0;
    let start = |year, month, day_of_month| days_from_civil(year, month, day_of_month) as f64 * day;
    match parts[..] {
        [year] if year > 0 => Some((start(year, 1, 1), start(year + 1, 1, 1))),
        [year, month] if (1..=12).contains(&month) => {
            let (next_year, next_month) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            Some((start(year, month, 1), start(next_year, next_month, 1)))
        }
        [year, month, day_of_month]
            if (1..=12).contains(&month) && (1..=31).contains(&day_of_month) =>
        {
            let first = start(year, month, day_of_month);
            Some((first, first + day))
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Has(String),
    Is(String),
    Greater(f64),
    Less(f64),
    Equal(f64),
    Missing,
    Present,
    /// Later than the end of the span.
    After(f64),
    /// Earlier than the start of the span.
    Before(f64),
    /// At or after the start of the span.
    Since(f64),
    /// Within this many seconds before now.
    During(f64),
}

#[derive(Clone, Debug, PartialEq)]
struct Test {
    field: Field,
    op: Op,
}

impl Test {
    fn matches(&self, item: &Item, now: u64) -> bool {
        if self.field == Field::Any {
            return match &self.op {
                Op::Has(wanted) => item
                    .texts()
                    .iter()
                    .any(|value| as_text(value).is_some_and(|text| text.contains(wanted))),
                Op::Is(wanted) => item
                    .texts()
                    .iter()
                    .any(|value| as_text(value).is_some_and(|text| text == *wanted)),
                _ => false,
            };
        }
        let value = item.value(self.field);
        let missing =
            value == Value::Missing || (self.field == Field::PlayCount && item.stats.plays == 0);
        match &self.op {
            Op::Missing => missing,
            Op::Present => !missing,
            Op::Has(wanted) => as_text(&value).is_some_and(|text| text.contains(wanted)),
            Op::Is(wanted) => as_text(&value).is_some_and(|text| text == *wanted),
            Op::Greater(limit) => as_number(&value).is_some_and(|value| value > *limit),
            Op::Less(limit) => as_number(&value).is_some_and(|value| value < *limit),
            Op::Equal(limit) => as_number(&value).is_some_and(|value| value == *limit),
            Op::After(limit) => as_number(&value).is_some_and(|value| value >= *limit),
            Op::Before(limit) => as_number(&value).is_some_and(|value| value < *limit),
            Op::Since(limit) => as_number(&value).is_some_and(|value| value >= *limit),
            Op::During(seconds) => {
                let now = now as f64;
                self.field.is_time()
                    && as_number(&value)
                        .is_some_and(|value| value >= now - seconds && value <= now + 60.0)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Clause {
    field: Field,
    value: String,
    negate: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
    Clause(Clause),
    Test(Test),
}

impl Node {
    fn matches(&self, item: &Item, now: u64) -> bool {
        match self {
            Self::And(nodes) => nodes.iter().all(|node| node.matches(item, now)),
            Self::Or(nodes) => nodes.iter().any(|node| node.matches(item, now)),
            Self::Not(node) => !node.matches(item, now),
            Self::Clause(clause) => clause.matches(item.track, item.path),
            Self::Test(test) => test.matches(item, now),
        }
    }

    fn uses_stats(&self) -> bool {
        match self {
            Self::And(nodes) | Self::Or(nodes) => nodes.iter().any(Self::uses_stats),
            Self::Not(node) => node.uses_stats(),
            Self::Clause(_) => false,
            Self::Test(test) => test.field.uses_stats(),
        }
    }

    fn uses_time(&self) -> bool {
        match self {
            Self::And(nodes) | Self::Or(nodes) => nodes.iter().any(Self::uses_time),
            Self::Not(node) => node.uses_time(),
            Self::Clause(_) => false,
            Self::Test(test) => matches!(test.op, Op::During(_)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct SortBy {
    field: Field,
    descending: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// `None` matches everything.
    root: Option<Node>,
    sort: Option<SortBy>,
    /// Unix seconds that `DURING LAST` counts back from.
    now: u64,
}

/// Splits on white space outside quotes, keeping the quotes in the token so
/// toggle_clause can rebuild the query without breaking multi-word values.
fn tokens(input: &str) -> Vec<String> {
    lex(input, false)
        .into_iter()
        .map(|token| token.text)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    text: String,
    /// Written in quotes or `%…%`: never a keyword.
    literal: bool,
}

/// Like `tokens`, but with `brackets` also splits off `(` and `)` and keeps
/// `%album artist%` together.
fn lex(input: &str, brackets: bool) -> Vec<Token> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut literal = false;
    let mut closing = None;
    let push = |current: &mut String, literal: &mut bool, result: &mut Vec<Token>| {
        if !current.is_empty() {
            result.push(Token {
                text: std::mem::take(current),
                literal: std::mem::take(literal),
            });
        }
    };
    for character in input.chars() {
        if let Some(end) = closing {
            current.push(character);
            if character == end {
                closing = None;
            }
            continue;
        }
        match character {
            '"' => {
                current.push(character);
                literal = true;
                closing = Some('"');
            }
            '%' if brackets && current.is_empty() => {
                current.push(character);
                literal = true;
                closing = Some('%');
            }
            '(' | ')' if brackets => {
                push(&mut current, &mut literal, &mut result);
                result.push(Token {
                    text: character.to_string(),
                    literal: false,
                });
            }
            character if character.is_whitespace() => {
                push(&mut current, &mut literal, &mut result);
            }
            character => current.push(character),
        }
    }
    push(&mut current, &mut literal, &mut result);
    result
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value)
}

fn parse_clause(token: &str) -> (Field, String, bool) {
    let (token, leading_not) = match token.strip_prefix('-') {
        Some(rest) => (rest, true),
        None => (token, false),
    };
    if let Some((name, value)) = token.split_once(':') {
        let field = match name.to_ascii_lowercase().as_str() {
            "title" => Field::Title,
            "artist" => Field::Artist,
            "album" => Field::Album,
            "albumartist" | "album_artist" => Field::AlbumArtist,
            "genre" => Field::Genre,
            "year" => Field::Year,
            "path" => Field::Path,
            "file" | "filename" => Field::Filename,
            "missing" => Field::Missing,
            _ => Field::Any,
        };
        if field != Field::Any {
            return (field, unquote(value).to_owned(), leading_not);
        }
    }
    // Plain quoted phrases must lose their quotes too; otherwise the literal
    // quote characters become part of the searched value.
    (Field::Any, unquote(token).to_owned(), leading_not)
}

const OPERATORS: [&str; 11] = [
    "HAS", "IS", "GREATER", "LESS", "EQUAL", "MISSING", "PRESENT", "AFTER", "BEFORE", "SINCE",
    "DURING",
];

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.at + offset)
    }

    /// True when the token at `offset` is the bare keyword `word`.
    fn is(&self, offset: usize, word: &str) -> bool {
        self.peek(offset)
            .is_some_and(|token| !token.literal && token.text == word)
    }

    /// AND, OR and NOT keep working in any letter case, as before.
    fn is_logic(&self, offset: usize, word: &str) -> bool {
        self.peek(offset)
            .is_some_and(|token| !token.literal && token.text.eq_ignore_ascii_case(word))
    }

    fn is_operator(&self, offset: usize) -> bool {
        OPERATORS.iter().any(|word| self.is(offset, word))
    }

    fn at_sort(&self) -> bool {
        self.is(0, "SORT")
            && (self.is(1, "BY") || self.is(1, "ASCENDING") || self.is(1, "DESCENDING"))
    }

    /// Ends an AND group: `OR`, `)`, `SORT BY` or the end.
    fn group_ends(&self) -> bool {
        self.peek(0).is_none() || self.is_logic(0, "OR") || self.is(0, ")") || self.at_sort()
    }

    fn or(&mut self, depth: usize) -> Option<Node> {
        let mut nodes = Vec::new();
        loop {
            nodes.extend(self.and(depth));
            if self.is_logic(0, "OR") {
                self.at += 1;
            } else if self.is(0, ")") && depth == 0 {
                // A stray closing bracket is skipped.
                self.at += 1;
            } else {
                break;
            }
        }
        match nodes.len() {
            0 => None,
            1 => nodes.pop(),
            _ => Some(Node::Or(nodes)),
        }
    }

    fn and(&mut self, depth: usize) -> Option<Node> {
        let mut nodes = Vec::new();
        while !self.group_ends() {
            if self.is_logic(0, "AND") || self.is(0, "&&") {
                self.at += 1;
                continue;
            }
            nodes.extend(self.not(depth));
        }
        match nodes.len() {
            0 => None,
            1 => nodes.pop(),
            _ => Some(Node::And(nodes)),
        }
    }

    fn not(&mut self, depth: usize) -> Option<Node> {
        if self.is_logic(0, "NOT") {
            self.at += 1;
            if self.group_ends() {
                return None;
            }
            return self.not(depth).map(|node| match node {
                Node::Not(inner) => *inner,
                Node::Clause(clause) => Node::Clause(Clause {
                    negate: !clause.negate,
                    ..clause
                }),
                node => Node::Not(Box::new(node)),
            });
        }
        self.primary(depth)
    }

    fn primary(&mut self, depth: usize) -> Option<Node> {
        if self.is(0, "(") {
            self.at += 1;
            let node = self.or(depth + 1);
            if self.is(0, ")") {
                self.at += 1;
            }
            return node;
        }
        if self.is(0, "ALL") {
            self.at += 1;
            return Some(Node::And(Vec::new()));
        }
        if self.is_operator(1) {
            return self.test();
        }
        let token = self.peek(0)?.text.clone();
        self.at += 1;
        let (field, value, negate) = parse_clause(&token);
        if value.is_empty() {
            return None;
        }
        if field == Field::Missing
            && !matches!(
                value.to_ascii_lowercase().as_str(),
                "true" | "yes" | "1" | "false" | "no" | "0"
            )
        {
            // A typo such as `missing:tru` must not silently invert the filter.
            return None;
        }
        Some(Node::Clause(Clause {
            field,
            value: value.to_lowercase(),
            negate,
        }))
    }

    /// The words of a HAS or IS value, up to the next keyword or condition.
    fn words(&mut self) -> String {
        let mut words = Vec::new();
        while !self.group_ends()
            && !self.is(0, "AND")
            && !self.is(0, "NOT")
            && !self.is(0, "&&")
            && !self.is_operator(1)
        {
            words.push(unquote(&self.tokens[self.at].text).to_owned());
            self.at += 1;
        }
        words.join(" ").to_lowercase()
    }

    /// One value after a comparison, if it is not a keyword.
    fn value(&mut self) -> Option<String> {
        if self.group_ends() || self.is(0, "AND") || self.is(0, "NOT") {
            return None;
        }
        let value = unquote(&self.tokens[self.at].text).to_owned();
        self.at += 1;
        Some(value)
    }

    fn test(&mut self) -> Option<Node> {
        let field = Field::named(&self.tokens[self.at].text);
        let operator = self.tokens[self.at + 1].text.clone();
        self.at += 2;
        let span = |field: Field, value: &str| -> Option<(f64, f64)> {
            if field.is_time() {
                parse_date(value)
            } else {
                parse_number(value).map(|number| (number, number))
            }
        };
        let op = match operator.as_str() {
            "HAS" => Op::Has(Some(self.words()).filter(|words| !words.is_empty())?),
            "IS" => Op::Is(Some(self.words()).filter(|words| !words.is_empty())?),
            "MISSING" => Op::Missing,
            "PRESENT" => Op::Present,
            "GREATER" => Op::Greater(parse_number(&self.value()?)?),
            "LESS" => Op::Less(parse_number(&self.value()?)?),
            "EQUAL" => Op::Equal(parse_number(&self.value()?)?),
            "AFTER" => {
                let (start, end) = span(field, &self.value()?)?;
                // A plain number is a point: AFTER 1965 means later than it.
                Op::After(if start == end { end + 1.0 } else { end })
            }
            "BEFORE" => Op::Before(span(field, &self.value()?)?.0),
            "SINCE" => Op::Since(span(field, &self.value()?)?.0),
            "DURING" => {
                if self.is(0, "LAST") {
                    self.at += 1;
                }
                let count = match self
                    .peek(0)
                    .and_then(|token| token.text.parse::<f64>().ok())
                {
                    Some(count) => {
                        self.at += 1;
                        count
                    }
                    None => 1.0,
                };
                let unit = self.value()?.to_ascii_uppercase();
                let seconds = match unit.trim_end_matches('S') {
                    "SECOND" => 1.0,
                    "MINUTE" => 60.0,
                    "HOUR" => 3_600.0,
                    "DAY" => 86_400.0,
                    "WEEK" => 604_800.0,
                    "MONTH" => 2_629_746.0,
                    "YEAR" => 31_556_952.0,
                    _ => return None,
                };
                Op::During(count * seconds)
            }
            _ => return None,
        };
        Some(Node::Test(Test { field, op }))
    }

    fn sort(&mut self) -> Option<SortBy> {
        if !self.at_sort() {
            return None;
        }
        self.at += 1;
        let descending = self.is(0, "DESCENDING");
        if self.is(0, "ASCENDING") || descending {
            self.at += 1;
        }
        if self.is(0, "BY") {
            self.at += 1;
        }
        let field = Field::named(&self.peek(0)?.text);
        Some(SortBy { field, descending })
    }
}

fn compare_values(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Missing, Value::Missing) => Ordering::Equal,
        (Value::Missing, _) => Ordering::Greater,
        (_, Value::Missing) => Ordering::Less,
        (Value::Number(a), Value::Number(b)) => a.total_cmp(b),
        (Value::Number(_), Value::Text(_)) => Ordering::Less,
        (Value::Text(_), Value::Number(_)) => Ordering::Greater,
        (Value::Text(a), Value::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

impl Query {
    pub fn compile(input: &str) -> Self {
        Self::compile_at(input, crate::listening::now())
    }

    pub fn compile_at(input: &str, now: u64) -> Self {
        let mut parser = Parser {
            tokens: lex(input, true),
            at: 0,
        };
        let mut root = parser.or(0);
        let sort = parser.sort();
        if matches!(&root, Some(Node::And(nodes)) if nodes.is_empty()) {
            root = None;
        }
        Self { root, sort, now }
    }

    /// True when the query has no condition and matches everything.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// True when the query needs play statistics (play count, first or last
    /// played) to match or sort.
    pub fn uses_stats(&self) -> bool {
        self.root.as_ref().is_some_and(Node::uses_stats)
            || self
                .sort
                .as_ref()
                .is_some_and(|sort| sort.field.uses_stats())
    }

    /// True when the result changes with the clock (`DURING LAST …`).
    pub fn uses_time(&self) -> bool {
        self.root.as_ref().is_some_and(Node::uses_time)
    }

    /// True when the query ends with `SORT BY`.
    pub fn sorts(&self) -> bool {
        self.sort.is_some()
    }

    /// `track` is `None` for rows whose metadata has not been indexed yet;
    /// those are still searchable by path and file name.
    #[cfg(test)]
    pub fn matches(&self, track: Option<&TrackInfo>, path: &Path) -> bool {
        self.matches_item(&Item {
            track,
            path,
            stats: Stats::default(),
        })
    }

    /// Reuse the needle across indexed rows. Unindexed paths and compound
    /// expressions still use the full evaluator, including its negation rules.
    pub fn prepared_text(&self) -> Option<(memchr::memmem::Finder<'_>, bool)> {
        let Node::Clause(Clause {
            field: Field::Any,
            value,
            negate,
        }) = self.root.as_ref()?
        else {
            return None;
        };
        Some((memchr::memmem::Finder::new(value.as_bytes()), *negate))
    }

    pub fn matches_item(&self, item: &Item) -> bool {
        self.root
            .as_ref()
            .is_none_or(|root| root.matches(item, self.now))
    }

    /// The order `SORT BY` asks for; equal rows keep their order.
    pub fn compare(&self, a: &Item, b: &Item) -> Ordering {
        let Some(sort) = &self.sort else {
            return Ordering::Equal;
        };
        let order = compare_values(&a.value(sort.field), &b.value(sort.field));
        if sort.descending {
            // Missing values stay at the end either way.
            match (a.value(sort.field), b.value(sort.field)) {
                (Value::Missing, _) | (_, Value::Missing) => order,
                _ => order.reverse(),
            }
        } else {
            order
        }
    }
}

impl Clause {
    fn matches(&self, track: Option<&TrackInfo>, path: &Path) -> bool {
        let contains = |value: &str| value.to_lowercase().contains(&self.value);
        let found = match self.field {
            Field::Title => track.is_some_and(|track| contains(&track.title)),
            Field::Artist => track.is_some_and(|track| contains(&track.artist)),
            Field::Album => track.is_some_and(|track| contains(&track.album)),
            Field::AlbumArtist => track.is_some_and(|track| contains(&track.album_artist)),
            Field::Genre => track.is_some_and(|track| contains(&track.genre)),
            Field::Year => track
                .is_some_and(|track| track.year.is_some_and(|year| contains(&year.to_string()))),
            Field::Path => match track.and_then(TrackInfo::search_path) {
                Some(prepared) => prepared.contains(&self.value),
                None => contains(&path.to_string_lossy()),
            },
            Field::Filename => path
                .file_name()
                .is_some_and(|name| contains(&name.to_string_lossy())),
            Field::Missing => {
                let wanted = matches!(self.value.as_str(), "true" | "yes" | "1");
                track.is_some_and(|track| track.missing) == wanted
            }
            // The prepared key already holds the lowercased path; lowercasing
            // every path on every search made a miss about five times slower.
            Field::Any => match track.filter(|track| !track.search_key.is_empty()) {
                Some(track) => track.search_key.contains(&self.value),
                None => contains(&path.to_string_lossy()),
            },
            _ => false,
        };
        found != self.negate
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum FacetKind {
    Artist,
    Album,
    Genre,
    Year,
}

impl FacetKind {
    pub const ALL: [Self; 4] = [Self::Artist, Self::Album, Self::Genre, Self::Year];

    pub fn label(self) -> &'static str {
        match self {
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Genre => "Genre",
            Self::Year => "Year",
        }
    }

    pub fn field(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Genre => "genre",
            Self::Year => "year",
        }
    }

    /// Stable slot for per-kind limits in the facet UI.
    pub fn index(self) -> usize {
        match self {
            Self::Artist => 0,
            Self::Album => 1,
            Self::Genre => 2,
            Self::Year => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facet {
    pub kind: FacetKind,
    pub value: String,
    pub count: usize,
}

impl Facet {
    pub fn clause(&self) -> String {
        clause(self.kind.field(), &self.value)
    }
}

fn clause(field: &str, value: &str) -> String {
    if value.chars().any(char::is_whitespace) {
        format!("{field}:\"{value}\"")
    } else {
        format!("{field}:{value}")
    }
}

/// Compare a single query token with a positive field clause. Quoting and
/// letter case are ignored so a chip stays active when the same clause was
/// typed by hand, and negative clauses are never mistaken for an active chip.
fn token_matches_clause(token: &str, field: &str, value: &str) -> bool {
    let (wanted_field, wanted_value, _) = parse_clause(&clause(field, value));
    let (actual_field, actual_value, negated) = parse_clause(token);
    !negated
        && actual_field == wanted_field
        && actual_value.to_lowercase() == wanted_value.to_lowercase()
}

/// True when `query` already contains the positive clause for `field`/`value`.
pub fn query_has_clause(query: &str, field: &str, value: &str) -> bool {
    tokens(query)
        .iter()
        .any(|token| token_matches_clause(token, field, value))
}

/// Most frequent values per facet, counted from indexed playlist metadata.
pub fn collect_facets(tracks: &[TrackInfo], per_kind: usize) -> Vec<Facet> {
    use std::collections::HashMap;
    if per_kind == 0 {
        return Vec::new();
    }
    // Borrow tag slices while counting. Allocate display strings once per
    // distinct value, and keep years numeric until the final sort.
    let mut counts: [HashMap<&str, usize>; 3] = Default::default();
    let mut years = HashMap::new();
    // Album imports often repeat the same tags across a whole run.
    // Count each identical run in one pass, preserving duplicate values
    // within multi-valued fields and non-adjacent occurrences.
    for run in tracks.chunk_by(|a, b| {
        a.year == b.year && a.album == b.album && a.artist == b.artist && a.genre == b.genre
    }) {
        let track = &run[0];
        let n = run.len();
        let [artists, albums, genres] = &mut counts;
        for value in crate::tagging::split_values(&track.artist) {
            *artists.entry(value).or_default() += n;
        }
        let album = track.album.trim();
        if !album.is_empty() {
            *albums.entry(album).or_default() += n;
        }
        for value in track
            .genre
            .split([';', '/'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *genres.entry(value).or_default() += n;
        }
        if let Some(year) = track.year {
            *years.entry(year).or_insert(0) += n;
        }
    }
    let mut result = Vec::new();
    for (kind, values) in [FacetKind::Artist, FacetKind::Album, FacetKind::Genre]
        .into_iter()
        .zip(counts)
    {
        let mut group: Vec<_> = values.into_iter().collect();
        group.sort_unstable_by(|(a, ac), (b, bc)| bc.cmp(ac).then_with(|| a.cmp(b)));
        result.extend(
            group
                .into_iter()
                .take(per_kind)
                .map(|(value, count)| Facet {
                    kind,
                    value: value.to_owned(),
                    count,
                }),
        );
    }
    let mut dates: Vec<_> = years
        .into_iter()
        .map(|(year, count)| Facet {
            kind: FacetKind::Year,
            value: year.to_string(),
            count,
        })
        .collect();
    dates.sort_unstable_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
    result.extend(dates.into_iter().take(per_kind));
    result
}

/// Add or remove one facet clause while preserving the rest of the query.
pub fn toggle_clause(query: &str, field: &str, value: &str) -> String {
    let mut existing = tokens(query);
    if let Some(position) = existing
        .iter()
        .position(|token| token_matches_clause(token, field, value))
    {
        existing.remove(position);
        return existing.join(" ");
    }
    existing.push(clause(field, value));
    existing.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn track() -> TrackInfo {
        let mut info = TrackInfo {
            title: "Help!".into(),
            artist: "The Beatles".into(),
            album: "Help!".into(),
            album_artist: "The Beatles".into(),
            missing: false,
            ..Default::default()
        };
        info.prepare_search(Path::new("Beatles/Help.flac"));
        info
    }

    #[test]
    fn an_empty_query_matches_everything() {
        let query = Query::compile("   ");
        assert!(query.matches(Some(&track()), Path::new("any.flac")));
    }

    #[test]
    fn plain_words_are_anded_across_fields() {
        let query = Query::compile("beatles help");
        assert!(query.matches(Some(&track()), Path::new("Beatles/Help.flac")));
        let mut other = TrackInfo {
            title: "Other".into(),
            album: "Other".into(),
            ..track()
        };
        other.prepare_search(Path::new("Beatles/Other.flac"));
        assert!(!query.matches(Some(&other), Path::new("Beatles/Other.flac")));
        // Rows without metadata remain searchable by path.
        assert!(query.matches(None, Path::new("Beatles/Help.flac")));
    }

    #[test]
    fn fields_quotes_and_negation_are_exact() {
        let query = Query::compile("artist:\"the beatles\" -album:live");
        assert!(query.matches(Some(&track()), Path::new("x.flac")));
        assert!(Query::compile("title:help AND").matches(Some(&track()), Path::new("x.flac")));

        let missing = TrackInfo {
            missing: true,
            ..track()
        };
        assert!(Query::compile("missing:true").matches(Some(&missing), Path::new("x.flac")));
        assert!(!Query::compile("missing:true").matches(Some(&track()), Path::new("x.flac")));
        assert!(Query::compile("file:help.flac").matches(None, Path::new("a/Help.flac")));
    }

    #[test]
    fn or_groups_and_not_work_without_parentheses() {
        let query = Query::compile("artist:beatles OR file:other.flac");
        assert!(query.matches(Some(&track()), Path::new("x.flac")));
        assert!(query.matches(None, Path::new("a/OTHER.flac")));
        assert!(!query.matches(None, Path::new("a/unrelated.flac")));

        let query = Query::compile("NOT artist:beatles");
        assert!(!query.matches(Some(&track()), Path::new("x.flac")));
        assert!(query.matches(Some(&TrackInfo::default()), Path::new("x.flac")));
    }

    #[test]
    fn facet_fields_filter_genre_and_year() {
        let mut track = track();
        track.genre = "Jazz; Bebop".into();
        track.year = Some(1959);
        assert!(Query::compile("genre:bebop").matches(Some(&track), Path::new("x.flac")));
        assert!(Query::compile("year:1959").matches(Some(&track), Path::new("x.flac")));
        assert!(!Query::compile("year:1960").matches(Some(&track), Path::new("x.flac")));
    }

    #[test]
    fn facet_values_are_counted_and_quoted_when_needed() {
        let mut first = track();
        first.genre = "Jazz".into();
        first.year = Some(1959);
        let mut second = first.clone();
        second.artist = "Miles Davis".into();
        let facets = collect_facets(&[first, second], 4);
        let genre = facets
            .iter()
            .find(|facet| facet.kind == FacetKind::Genre)
            .expect("genre facet");
        assert_eq!(genre.value, "Jazz");
        assert_eq!(genre.count, 2);
        let year = facets
            .iter()
            .find(|facet| facet.kind == FacetKind::Year)
            .expect("year facet");
        assert_eq!(year.clause(), "year:1959");

        let quoted = Facet {
            kind: FacetKind::Artist,
            value: "The Beatles".into(),
            count: 1,
        };
        assert_eq!(quoted.clause(), "artist:\"The Beatles\"");
    }

    #[test]
    fn facet_limits_keep_counts_and_lexical_ties_per_kind() {
        let mut t = track();
        t.artist = " B ; A ;; B ".into();
        t.album = " Z / Y ".into();
        t.genre = "Rock / Jazz; ;Pop".into();
        t.year = Some(999);
        let mut u = t.clone();
        u.year = Some(2001);
        let tracks = [t, u];
        assert!(collect_facets(&tracks, 0).is_empty());
        let facets = collect_facets(&tracks, 1);
        let values: Vec<_> = facets.iter().map(|f| (f.value.as_str(), f.count)).collect();
        assert_eq!(values, [("B", 4), ("Z / Y", 2), ("Jazz", 2), ("2001", 1)]);
    }

    #[test]
    fn repeated_facets_do_not_depend_on_input_order() {
        let mut a = track();
        a.artist = "One; Two".into();
        a.genre = "A/B".into();
        a.year = Some(2022);
        let mut b = a.clone();
        b.genre = "A".into();
        let runs = collect_facets(&[a.clone(), a.clone(), b.clone()], usize::MAX);
        assert_eq!(runs, collect_facets(&[a.clone(), b, a], usize::MAX));
        assert_eq!(runs.iter().find(|f| f.value == "B").unwrap().count, 2);
    }

    #[test]
    fn toggling_a_facet_preserves_other_clauses() {
        let query = toggle_clause("title:help", "genre", "Jazz");
        assert_eq!(query, "title:help genre:Jazz");
        let query = toggle_clause(&query, "genre", "Jazz");
        assert_eq!(query, "title:help");
        let query = toggle_clause("", "artist", "The Beatles");
        assert_eq!(query, "artist:\"The Beatles\"");
    }

    #[test]
    fn active_facet_is_found_ignoring_case_and_quoting() {
        assert!(query_has_clause(
            "artist:\"the beatles\"",
            "artist",
            "The Beatles"
        ));
        assert!(query_has_clause("genre:jazz OR year:1959", "genre", "Jazz"));
        assert!(!query_has_clause("-artist:beatles", "artist", "Beatles"));
        assert!(!query_has_clause("album:beatles", "artist", "Beatles"));
        assert_eq!(
            toggle_clause("title:help ARTIST:\"the beatles\"", "artist", "The Beatles"),
            "title:help"
        );
        assert_eq!(
            toggle_clause("-artist:beatles", "artist", "Beatles"),
            "-artist:beatles artist:Beatles"
        );
    }

    #[test]
    fn plain_quoted_phrases_match_without_their_quotes() {
        let query = Query::compile("\"the beatles\"");
        assert_eq!(
            query.root,
            Some(Node::Clause(Clause {
                field: Field::Any,
                value: "the beatles".into(),
                negate: false
            }))
        );
        assert!(query.matches(Some(&track()), Path::new("x.flac")));

        let excluded = Query::compile("-\"the beatles\"");
        assert!(!excluded.matches(Some(&track()), Path::new("x.flac")));
        assert!(excluded.matches(Some(&TrackInfo::default()), Path::new("x.flac")));
    }

    #[test]
    fn unknown_missing_values_are_ignored_instead_of_disabling_the_filter() {
        assert!(Query::compile("missing:tru").is_empty());
        assert!(Query::compile("missing:tru").matches(Some(&track()), Path::new("x.flac")));
        assert!(!Query::compile("missing:false").is_empty());
    }

    #[test]
    fn two_active_facets_can_be_removed_individually() {
        let mut query = toggle_clause("", "artist", "The Beatles");
        query = toggle_clause(&query, "album", "Help!");
        assert_eq!(query, "artist:\"The Beatles\" album:Help!");
        assert!(query_has_clause(&query, "artist", "The Beatles"));
        assert!(query_has_clause(&query, "album", "Help!"));

        query = toggle_clause(&query, "artist", "The Beatles");
        assert_eq!(query, "album:Help!");
        assert!(!query_has_clause(&query, "artist", "The Beatles"));
        assert!(query_has_clause(&query, "album", "Help!"));

        let mut quoted_album = toggle_clause("", "album", "The White Album");
        quoted_album = toggle_clause(&quoted_album, "genre", "Rock");
        assert_eq!(quoted_album, "album:\"The White Album\" genre:Rock");
        assert!(query_has_clause(&quoted_album, "album", "The White Album"));
    }

    #[test]
    fn folders_in_the_path_are_found_from_the_prepared_key() {
        let path = Path::new("D:/Music/Soundtracks/Help.flac");
        let mut info = track();
        info.prepare_search(path);
        assert_eq!(info.search_path(), Some("d:/music/soundtracks/help.flac"));
        for text in ["soundtracks", "path:SOUNDTRACKS", "\"music/sound\""] {
            assert!(Query::compile(text).matches(Some(&info), path), "{text}");
        }
        assert!(!Query::compile("jazz").matches(Some(&info), path));
        assert!(!Query::compile("path:beatles").matches(Some(&info), path));
        // Metadata that was never prepared falls back to the real path.
        let unprepared = TrackInfo {
            title: "Help!".into(),
            ..Default::default()
        };
        assert!(Query::compile("soundtracks").matches(Some(&unprepared), path));
        assert!(Query::compile("path:soundtracks").matches(Some(&unprepared), path));
    }

    fn song(title: &str, artist: &str, year: u16, seconds: u64) -> TrackInfo {
        let mut info = TrackInfo {
            title: title.into(),
            artist: artist.into(),
            album: "Album".into(),
            year: Some(year),
            duration: Some(std::time::Duration::from_secs(seconds)),
            number: Some(3),
            ..Default::default()
        };
        info.prepare_search(Path::new("x.flac"));
        info
    }

    fn item<'a>(track: &'a TrackInfo, stats: Stats) -> Item<'a> {
        Item {
            track: Some(track),
            path: Path::new("Music/x.flac"),
            stats,
        }
    }

    const NOW: u64 = 1_780_000_000;

    fn check(query: &str, track: &TrackInfo, stats: Stats) -> bool {
        Query::compile_at(query, NOW).matches_item(&item(track, stats))
    }

    #[test]
    fn conditions_compare_text_numbers_and_presence() {
        let help = song("Help!", "The Beatles", 1965, 139);
        let none = Stats::default();
        assert!(check("artist HAS beatles", &help, none));
        assert!(check("artist HAS the beat", &help, none));
        assert!(check("%artist% IS the beatles", &help, none));
        assert!(!check("artist IS beatles", &help, none));
        assert!(check("date AFTER 1964", &help, none));
        assert!(!check("date AFTER 1965", &help, none));
        assert!(check("date SINCE 1965", &help, none));
        assert!(check("year BEFORE 1966 AND year GREATER 1960", &help, none));
        assert!(check("length LESS 2:30", &help, none));
        assert!(!check("length GREATER 3:00", &help, none));
        assert!(check("tracknumber EQUAL 3", &help, none));
        assert!(check("genre MISSING", &help, none));
        assert!(check("title PRESENT", &help, none));
        assert!(check("rating MISSING", &help, none));
        assert!(!check("rating GREATER 3", &help, none));
        assert!(check("* HAS help", &help, none));
        assert!(check("ALL", &help, none));
    }

    #[test]
    fn brackets_not_and_or_combine_conditions() {
        let help = song("Help!", "The Beatles", 1965, 139);
        let none = Stats::default();
        assert!(check(
            "artist HAS beatles AND (date AFTER 1970 OR title IS help!)",
            &help,
            none
        ));
        assert!(!check(
            "artist HAS beatles AND (date AFTER 1970 OR title IS yesterday)",
            &help,
            none
        ));
        assert!(check("NOT (artist HAS abba OR genre PRESENT)", &help, none));
        assert!(!check("NOT artist HAS beatles", &help, none));
        // Without AND, a new condition starts after the value.
        assert!(check("artist HAS beatles title HAS help", &help, none));
        assert!(!check(
            "artist HAS beatles title HAS yesterday",
            &help,
            none
        ));
        // Old and new syntax mix.
        assert!(check("help year GREATER 1960", &help, none));
        assert!(check("-abba (artist:beatles)", &help, none));
        // Lower-case words are plain search words, not keywords.
        assert!(!check("beatles is great", &help, none));
        // Brackets that do not close are forgiven.
        assert!(check("(artist HAS beatles", &help, none));
        assert!(check("artist HAS beatles)", &help, none));
    }

    #[test]
    fn play_statistics_and_time_spans() {
        let help = song("Help!", "The Beatles", 1965, 139);
        let day = 86_400;
        let recent = Stats {
            plays: 4,
            first: NOW - 40 * day,
            last: NOW - 3 * day,
            added: NOW - 100 * day,
            rating: Some(4),
        };
        let never = Stats::default();
        assert!(check("playcount GREATER 3", &help, recent));
        assert!(check("play_count MISSING", &help, never));
        assert!(check("playcount LESS 1", &help, never));
        assert!(check("last_played DURING LAST 1 WEEK", &help, recent));
        assert!(!check("last_played DURING LAST 2 DAYS", &help, recent));
        assert!(!check("%first played% DURING LAST 2 WEEKS", &help, recent));
        assert!(!check("last_played DURING LAST 2 WEEKS", &help, never));
        assert!(check("last_played AFTER 2025", &help, recent));
        assert!(check("last_played BEFORE 2027-01-01", &help, recent));
        assert!(!check("last_played SINCE 2027", &help, recent));
        assert!(check("rating GREATER 3", &help, recent));
        assert!(check("rating IS 4", &help, recent));
        assert!(check("rating MISSING", &help, never));
        assert!(check("added DURING LAST 4 MONTHS", &help, recent));
        assert!(!check("%added% DURING LAST 2 MONTHS", &help, recent));
        assert!(check("added MISSING", &help, never));
        // A rating in the file's tag counts until one is given here, and a
        // rating cleared here (0) hides the tag's.
        let mut tagged = help.clone();
        tagged.rating = Some(2);
        assert!(check("rating EQUAL 2", &tagged, never));
        assert!(check("rating EQUAL 4", &tagged, recent));
        let cleared = Stats {
            rating: Some(0),
            ..Stats::default()
        };
        assert!(check("rating MISSING", &tagged, cleared));
        assert!(Query::compile("rating GREATER 3").uses_stats());
        let query = Query::compile_at("last_played DURING LAST 2 WEEKS", NOW);
        assert!(query.uses_stats() && query.uses_time());
        assert!(!Query::compile("artist HAS x").uses_stats());
    }

    #[test]
    fn dates_are_read_as_spans() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(parse_date("2024"), Some((1_704_067_200.0, 1_735_689_600.0)));
        assert_eq!(
            parse_date("2024-02"),
            Some((1_706_745_600.0, 1_709_251_200.0))
        );
        assert_eq!(parse_date("2024-13"), None);
        assert_eq!(parse_number("3:30"), Some(210.0));
        assert_eq!(parse_number("1965-08-06"), Some(1965.0));
    }

    #[test]
    fn sort_by_orders_rows_and_keeps_missing_values_last() {
        let a = song("A", "Zed", 1990, 100);
        let b = song("B", "Abba", 1970, 300);
        let mut c = song("C", "Moby", 1980, 200);
        c.year = None;
        let stats = |plays| Stats {
            plays,
            ..Stats::default()
        };
        let items = [item(&a, stats(1)), item(&b, stats(9)), item(&c, stats(5))];
        let order = |text: &str| {
            let query = Query::compile_at(text, NOW);
            assert!(query.sorts(), "{text}");
            let mut rows: Vec<&Item> = items.iter().collect();
            rows.sort_by(|x, y| query.compare(x, y));
            rows.iter()
                .map(|item| item.track.unwrap().title.clone())
                .collect::<String>()
        };
        assert_eq!(order("ALL SORT BY artist"), "BCA");
        assert_eq!(order("SORT BY date"), "BAC");
        assert_eq!(order("SORT DESCENDING BY date"), "ABC");
        assert_eq!(order("ALL SORT DESCENDING BY playcount"), "BCA");
        assert_eq!(order("length GREATER 50 SORT ASCENDING BY length"), "ACB");
        let query = Query::compile_at("artist HAS a SORT BY title", NOW);
        assert!(query.matches_item(&items[1]));
        assert!(!Query::compile("sort by title").sorts());
    }
}
