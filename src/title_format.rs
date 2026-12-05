//! A subset of foobar2000's title formatting language, used for custom
//! playlist columns and the title column.
//!
//! - `%field%` inserts a tag; a missing field prints `?`.
//! - `[...]` prints its contents only if at least one field inside was found.
//! - `'...'` is literal text (`''` is an apostrophe); `$$`, `%%`, `[[`
//!   and `]]` are not needed: quote special characters instead.
//! - `$name(arg, ...)` calls a function, for example `$if2(%album artist%,%artist%)`.

use crate::library::TrackInfo;
use std::{collections::HashMap, path::Path};

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Text(String),
    Field(String),
    Optional(Vec<Node>),
    Call(String, Vec<Vec<Node>>),
}

/// A parsed format string; parse once, evaluate per row.
#[derive(Clone, Debug, PartialEq)]
pub struct Script(Vec<Node>);

/// What a format can read for one row.
pub trait Fields {
    /// `None` for an unknown field name, `Some("")` for a known but empty one.
    fn field(&self, name: &str) -> Option<String>;
}

#[derive(Default)]
struct Value {
    text: String,
    /// foobar2000's "evaluates to true": a field was found somewhere inside.
    found: bool,
}

impl Script {
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut parser = Parser {
            chars: source.chars().collect(),
            at: 0,
        };
        let nodes = parser.nodes(Context::Top)?;
        Ok(Self(nodes))
    }

    pub fn format(&self, fields: &dyn Fields) -> String {
        sequence(&self.0, fields).text
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Top,
    Optional,
    Argument,
}

struct Parser {
    chars: Vec<char>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn nodes(&mut self, context: Context) -> Result<Vec<Node>, String> {
        let mut nodes = Vec::new();
        let mut text = String::new();
        let flush = |text: &mut String, nodes: &mut Vec<Node>| {
            if !text.is_empty() {
                nodes.push(Node::Text(std::mem::take(text)));
            }
        };
        while let Some(c) = self.peek() {
            match (c, context) {
                (']', Context::Optional) | (',' | ')', Context::Argument) => break,
                ('%', _) => {
                    flush(&mut text, &mut nodes);
                    self.at += 1;
                    let name = self.until('%').ok_or("A % field is not closed")?;
                    nodes.push(Node::Field(name.trim().to_lowercase()));
                }
                ('\'', _) => {
                    self.at += 1;
                    let quoted = self.until('\'').ok_or("A ' quote is not closed")?;
                    text.push_str(if quoted.is_empty() { "'" } else { &quoted });
                }
                ('[', _) => {
                    flush(&mut text, &mut nodes);
                    self.at += 1;
                    let inner = self.nodes(Context::Optional)?;
                    if self.peek() != Some(']') {
                        return Err("A [ is not closed".into());
                    }
                    self.at += 1;
                    nodes.push(Node::Optional(inner));
                }
                ('$', _) => {
                    flush(&mut text, &mut nodes);
                    self.at += 1;
                    nodes.push(self.call()?);
                }
                _ => {
                    text.push(c);
                    self.at += 1;
                }
            }
        }
        flush(&mut text, &mut nodes);
        Ok(nodes)
    }

    fn until(&mut self, end: char) -> Option<String> {
        let start = self.at;
        let length = self.chars[start..].iter().position(|&c| c == end)?;
        self.at = start + length + 1;
        Some(self.chars[start..start + length].iter().collect())
    }

    fn call(&mut self) -> Result<Node, String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            self.at += 1;
        }
        let name: String = self.chars[start..self.at].iter().collect();
        if name.is_empty() {
            return Err("$ must be followed by a function name".into());
        }
        if self.peek() != Some('(') {
            return Err(format!("${name} needs ( after its name"));
        }
        self.at += 1;
        let mut arguments = Vec::new();
        loop {
            arguments.push(self.nodes(Context::Argument)?);
            match self.peek() {
                Some(',') => self.at += 1,
                Some(')') => {
                    self.at += 1;
                    break;
                }
                _ => return Err(format!("${name}( is not closed")),
            }
        }
        // `$f()` has no arguments rather than one empty one.
        if arguments.len() == 1 && arguments[0].is_empty() {
            arguments.clear();
        }
        Ok(Node::Call(name.to_lowercase(), arguments))
    }
}

fn sequence(nodes: &[Node], fields: &dyn Fields) -> Value {
    let mut out = Value::default();
    for node in nodes {
        let value = evaluate(node, fields);
        out.text.push_str(&value.text);
        out.found |= value.found;
    }
    out
}

fn evaluate(node: &Node, fields: &dyn Fields) -> Value {
    match node {
        Node::Text(text) => Value {
            text: text.clone(),
            found: false,
        },
        Node::Field(name) => match fields.field(name) {
            Some(text) if !text.is_empty() => Value { text, found: true },
            _ => Value {
                text: "?".into(),
                found: false,
            },
        },
        Node::Optional(inner) => {
            let value = sequence(inner, fields);
            if value.found { value } else { Value::default() }
        }
        Node::Call(name, arguments) => call(name, arguments, fields),
    }
}

fn number(text: &str) -> i64 {
    let text = text.trim_start();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<i64>().map_or(0, |n| sign * n)
}

fn flag(found: bool) -> Value {
    Value {
        text: String::new(),
        found,
    }
}

fn call(name: &str, arguments: &[Vec<Node>], fields: &dyn Fields) -> Value {
    let arg = |index: usize| sequence(&arguments[index], fields);
    let count = arguments.len();
    let invalid = || Value {
        text: format!("[INVALID ${} SYNTAX]", name.to_uppercase()),
        found: false,
    };
    let text_value = |text: String, found: bool| Value { text, found };
    match (name, count) {
        ("if", 2 | 3) => {
            if arg(0).found {
                arg(1)
            } else if count == 3 {
                arg(2)
            } else {
                Value::default()
            }
        }
        ("if2", 2) => {
            let first = arg(0);
            if first.found { first } else { arg(1) }
        }
        ("if3", 2..) => (0..count - 1)
            .map(arg)
            .find(|value| value.found)
            .unwrap_or_else(|| arg(count - 1)),
        ("ifequal" | "ifgreater", 4) => {
            let (a, b) = (number(&arg(0).text), number(&arg(1).text));
            let yes = if name == "ifequal" { a == b } else { a > b };
            arg(if yes { 2 } else { 3 })
        }
        ("not", 1) => flag(!arg(0).found),
        ("and", _) => flag((0..count).all(|i| arg(i).found)),
        ("or", _) => flag((0..count).any(|i| arg(i).found)),
        ("strcmp", 2) => flag(arg(0).text == arg(1).text),
        ("stricmp", 2) => flag(arg(0).text.to_lowercase() == arg(1).text.to_lowercase()),
        ("upper" | "lower" | "caps" | "trim" | "len", 1) => {
            let value = arg(0);
            let text = match name {
                "upper" => value.text.to_uppercase(),
                "lower" => value.text.to_lowercase(),
                "caps" => capitalize(&value.text),
                "trim" => value.text.trim().to_owned(),
                _ => value.text.chars().count().to_string(),
            };
            text_value(text, value.found)
        }
        ("repeat", 2) => {
            let value = arg(0);
            let times = number(&arg(1).text).clamp(0, 100) as usize;
            text_value(value.text.repeat(times), value.found)
        }
        ("num", 2) => {
            let value = arg(0);
            let width = number(&arg(1).text).clamp(0, 32) as usize;
            let n = number(&value.text);
            text_value(format!("{n:0width$}"), value.found)
        }
        ("left" | "cut" | "right", 2) => {
            let value = arg(0);
            let n = number(&arg(1).text).max(0) as usize;
            let chars: Vec<char> = value.text.chars().collect();
            let text = if name == "right" {
                chars[chars.len().saturating_sub(n)..].iter().collect()
            } else {
                chars.iter().take(n).collect()
            };
            text_value(text, value.found)
        }
        ("pad" | "pad_right", 2 | 3) => {
            let value = arg(0);
            let width = number(&arg(1).text).clamp(0, 256) as usize;
            let fill = if count == 3 {
                arg(2).text.chars().next().unwrap_or(' ')
            } else {
                ' '
            };
            let missing = width.saturating_sub(value.text.chars().count());
            let padding: String = std::iter::repeat_n(fill, missing).collect();
            let text = if name == "pad" {
                format!("{}{padding}", value.text)
            } else {
                format!("{padding}{}", value.text)
            };
            text_value(text, value.found)
        }
        ("replace", 3..) if count % 2 == 1 => {
            let value = arg(0);
            let mut text = value.text;
            for pair in (1..count).step_by(2) {
                let from = arg(pair).text;
                if !from.is_empty() {
                    text = text.replace(&from, &arg(pair + 1).text);
                }
            }
            text_value(text, value.found)
        }
        ("add" | "sub" | "mul" | "div" | "mod", 2..) => {
            let values: Vec<Value> = (0..count).map(arg).collect();
            let found = values.iter().any(|value| value.found);
            let mut numbers = values.iter().map(|value| number(&value.text));
            let first = numbers.next().unwrap_or(0);
            let result = numbers.fold(first, |a, b| match name {
                "add" => a.saturating_add(b),
                "sub" => a.saturating_sub(b),
                "mul" => a.saturating_mul(b),
                "div" => a.checked_div(b).unwrap_or(0),
                _ => a.checked_rem(b).unwrap_or(0),
            });
            text_value(result.to_string(), found)
        }
        (
            "if" | "if2" | "if3" | "ifequal" | "ifgreater" | "not" | "strcmp" | "stricmp" | "upper"
            | "lower" | "caps" | "trim" | "len" | "num" | "left" | "cut" | "right" | "pad"
            | "pad_right" | "replace" | "add" | "sub" | "mul" | "div" | "mod",
            _,
        ) => invalid(),
        _ => Value {
            text: "[UNKNOWN FUNCTION]".into(),
            found: false,
        },
    }
}

fn capitalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start = c.is_whitespace();
    }
    out
}

/// Fields of one playlist row: its tags if they were read, else the path only.
/// Listening statistics are looked up only when a format asks for them.
pub struct Track<'a> {
    pub info: Option<&'a TrackInfo>,
    pub path: &'a Path,
    pub listening: Option<&'a crate::listening::Listening>,
    pub favorite: bool,
}

impl<'a> Track<'a> {
    pub fn new(info: Option<&'a TrackInfo>, path: &'a Path) -> Self {
        Self {
            info,
            path,
            listening: None,
            favorite: false,
        }
    }

    pub fn with_context(
        mut self,
        listening: &'a crate::listening::Listening,
        favorite: bool,
    ) -> Self {
        self.listening = Some(listening);
        self.favorite = favorite;
        self
    }
}

/// `YYYY-MM-DD` (UTC) for Unix seconds; sorts correctly as text.
pub fn date_text(secs: u64) -> String {
    // Howard Hinnant's days-to-civil algorithm.
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn duration_text(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Fields for Track<'_> {
    fn field(&self, name: &str) -> Option<String> {
        let name = name.strip_prefix('_').unwrap_or(name);
        let info = self.info;
        let tag = |get: fn(&TrackInfo) -> &str| info.map(get).unwrap_or("").to_owned();
        let stem = || {
            self.path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Some(match name {
            "title" => {
                let title = tag(|t| &t.title);
                if title.is_empty() { stem() } else { title }
            }
            "artist" => {
                let artist = tag(|t| &t.artist);
                if artist.is_empty() {
                    tag(|t| &t.album_artist)
                } else {
                    artist
                }
            }
            "album artist" | "albumartist" => {
                let artist = tag(|t| &t.album_artist);
                if artist.is_empty() {
                    tag(|t| &t.artist)
                } else {
                    artist
                }
            }
            "album" => tag(|t| &t.album),
            "genre" => tag(|t| &t.genre),
            "date" | "year" => info
                .and_then(|t| t.year)
                .map_or_else(String::new, |y| y.to_string()),
            "tracknumber" | "track" => info
                .and_then(|t| t.number)
                .map_or_else(String::new, |n| format!("{n:02}")),
            "discnumber" | "disc" => info
                .and_then(|t| t.disc)
                .map_or_else(String::new, |n| n.to_string()),
            "length" => info
                .and_then(|t| t.duration)
                .map_or_else(String::new, |d| duration_text(d.as_secs())),
            "length_seconds" => info
                .and_then(|t| t.duration)
                .map_or_else(String::new, |d| d.as_secs().to_string()),
            "filename" => stem(),
            "filename_ext" => self
                .path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "ext" | "extension" => self
                .path
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            "directory" => self
                .path
                .parent()
                .and_then(Path::file_name)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "path" => self.path.display().to_string(),
            "play_count" | "first_played" | "last_played" | "added" | "rating" => {
                let song = self
                    .listening
                    .and_then(|listening| listening.song(self.path));
                match (name, song) {
                    ("play_count", Some(song)) if song.plays > 0 => song.plays.to_string(),
                    ("first_played", Some(song)) if song.first > 0 => date_text(song.first),
                    ("last_played", Some(song)) if song.last > 0 => date_text(song.last),
                    ("added", Some(song)) if song.added > 0 => date_text(song.added),
                    ("rating", song) => crate::listening::effective_rating(
                        song.and_then(|song| song.rating),
                        info.and_then(|t| t.rating),
                    )
                    .map_or_else(String::new, |stars| stars.to_string()),
                    _ => String::new(),
                }
            }
            "dynamic range" | "dr" => crate::analysis::stored(self.path)
                .map_or_else(String::new, |stored| stored.track.to_string()),
            "album dynamic range" => crate::analysis::stored(self.path)
                .and_then(|stored| stored.album)
                .map_or_else(String::new, |album| album.to_string()),
            "favorite" => {
                if self.favorite {
                    "1".into()
                } else {
                    String::new()
                }
            }
            _ => return None,
        })
    }
}

/// Parsed formats by source text, so rows do not parse every frame.
#[derive(Default)]
pub struct Cache(HashMap<String, Script>);

impl Cache {
    pub fn get(&mut self, source: &str) -> &Script {
        if !self.0.contains_key(source) {
            if self.0.len() > 64 {
                self.0.clear();
            }
            let script = Script::parse(source)
                .unwrap_or_else(|_| Script(vec![Node::Text("[FORMAT ERROR]".into())]));
            self.0.insert(source.to_owned(), script);
        }
        &self.0[source]
    }
}

/// A user-defined playlist column.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Column {
    pub name: String,
    pub format: String,
    pub width: f32,
    pub align_right: bool,
}

impl Default for Column {
    fn default() -> Self {
        Self {
            name: "Album".into(),
            format: "%album%".into(),
            width: 160.0,
            align_right: false,
        }
    }
}

/// Ready-made columns offered in Settings.
pub const PRESETS: &[(&str, &str, f32, bool)] = &[
    ("Artist", "%artist%", 160.0, false),
    ("Album", "%album%", 180.0, false),
    ("Album artist", "%album artist%", 160.0, false),
    ("Year", "[%date%]", 50.0, true),
    ("Genre", "[%genre%]", 110.0, false),
    ("Disc", "[%discnumber%]", 40.0, true),
    ("Format", "$upper(%ext%)", 60.0, false),
    ("Folder", "%directory%", 160.0, false),
    ("Plays", "[%play_count%]", 50.0, true),
    ("Last played", "[%last_played%]", 90.0, false),
    ("Rating", "$repeat(★,%rating%)", 70.0, false),
    ("Added", "[%added%]", 90.0, false),
    ("Favorite", "$if(%favorite%,♥)", 30.0, false),
    ("DR", "[DR%dynamic range%]", 50.0, true),
    (
        "Artist - Album",
        "%album artist%[ - '['%date%']'] - %album%",
        260.0,
        false,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, time::Duration};

    struct Map(Vec<(&'static str, &'static str)>);
    impl Fields for Map {
        fn field(&self, name: &str) -> Option<String> {
            self.0
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    fn run(source: &str, fields: &[(&'static str, &'static str)]) -> String {
        Script::parse(source).unwrap().format(&Map(fields.to_vec()))
    }

    #[test]
    fn fields_literals_and_missing_values() {
        let fields = [("artist", "Air"), ("title", "Alpha"), ("genre", "")];
        assert_eq!(run("%artist% - %title%", &fields), "Air - Alpha");
        assert_eq!(run("%genre%|%nope%", &fields), "?|?");
        assert_eq!(run("'%artist%' [x] it''s", &fields), "%artist%  it's");
        assert_eq!(run("a, (b)", &fields), "a, (b)");
    }

    #[test]
    fn optional_sections_hide_when_nothing_inside_was_found() {
        let fields = [("artist", "Air"), ("date", "")];
        assert_eq!(run("%artist%[ (%date%)]", &fields), "Air");
        assert_eq!(run("[%artist% ]end", &fields), "Air end");
        assert_eq!(run("[[%date%] %artist%]", &fields), " Air");
    }

    #[test]
    fn conditions_and_text_functions() {
        let fields = [("artist", "air"), ("album artist", ""), ("n", "7")];
        assert_eq!(run("$if2(%album artist%,%artist%)", &fields), "air");
        assert_eq!(run("$if(%album artist%,yes,no)", &fields), "no");
        assert_eq!(run("$if3(%x%,%album artist%,%artist%,z)", &fields), "air");
        assert_eq!(
            run("$upper(%artist%) $caps(hello wORLD)", &fields),
            "AIR Hello World"
        );
        assert_eq!(
            run("$num(%n%,3)|$pad_right(%n%,3,0)|$left(abcdef,2)", &fields),
            "007|007|ab"
        );
        assert_eq!(
            run("$replace(a-b-c,-,+)|$len(%artist%)", &fields),
            "a+b+c|3"
        );
        assert_eq!(
            run("$add(%n%,3)|$div(7,0)|$ifgreater(%n%,5,big,small)", &fields),
            "10|0|big"
        );
        assert_eq!(run("$if($not(%album artist%),solo)", &fields), "solo");
        assert_eq!(
            run("$nope(x)|$if(x)", &fields),
            "[UNKNOWN FUNCTION]|[INVALID $IF SYNTAX]"
        );
    }

    #[test]
    fn functions_carry_the_found_flag_into_optional_sections() {
        let fields = [("artist", "Air"), ("date", "")];
        assert_eq!(run("[$upper(%date%) ]x", &fields), "x");
        assert_eq!(run("[$upper(%artist%) ]x", &fields), "AIR x");
    }

    #[test]
    fn broken_formats_report_an_error() {
        for source in ["%artist", "[%artist%", "'open", "$if(a", "$(x)", "$if x"] {
            assert!(Script::parse(source).is_err(), "{source}");
        }
        let mut cache = Cache::default();
        assert_eq!(cache.get("[%x").format(&Map(Vec::new())), "[FORMAT ERROR]");
    }

    #[test]
    fn track_fields_fall_back_like_foobar2000() {
        let path = PathBuf::from("Music/Air/Moon Safari/01 La Femme.flac");
        let info = TrackInfo {
            title: String::new(),
            artist: "Air".into(),
            album: "Moon Safari".into(),
            number: Some(1),
            disc: Some(2),
            year: Some(1998),
            duration: Some(Duration::from_secs(3725)),
            ..TrackInfo::default()
        };
        let track = Track::new(Some(&info), &path);
        let format = |s: &str| Script::parse(s).unwrap().format(&track);
        assert_eq!(format("%title%"), "01 La Femme");
        assert_eq!(
            format("%album artist%|%date%|%tracknumber%|%disc%"),
            "Air|1998|01|2"
        );
        assert_eq!(
            format("%length%|%ext%|%directory%"),
            "1:02:05|flac|Moon Safari"
        );
        let bare = Track::new(None, &path);
        assert_eq!(
            Script::parse("[%artist% - ]%title%").unwrap().format(&bare),
            "01 La Femme"
        );
    }

    #[test]
    fn rating_and_date_added_come_from_the_library_or_the_tag() {
        let path = PathBuf::from("Music/a.flac");
        let info = TrackInfo {
            rating: Some(2),
            ..TrackInfo::default()
        };
        let mut listening = crate::listening::Listening::default();
        let format = |listening: &crate::listening::Listening, source: &str| {
            let track = Track::new(Some(&info), &path).with_context(listening, false);
            Script::parse(source).unwrap().format(&track)
        };
        // The tag's two stars count until a rating is given here.
        assert_eq!(format(&listening, "%rating%|$repeat(*,%rating%)"), "2|**");
        assert_eq!(format(&listening, "[%added%]"), "");
        listening.set_rating(&path, 5);
        listening.mark_added([path.as_path()], 951_782_400);
        assert_eq!(format(&listening, "%rating%|%added%"), "5|2000-02-29");
        listening.set_rating(&path, 0);
        assert_eq!(format(&listening, "[%rating%]$repeat(*,%rating%)"), "");
    }

    #[test]
    fn dates_are_utc_calendar_days() {
        assert_eq!(date_text(0), "1970-01-01");
        assert_eq!(date_text(951_782_400), "2000-02-29");
        assert_eq!(date_text(1_798_675_199), "2026-12-30");
    }

    #[test]
    fn presets_parse() {
        for (name, format, _, _) in PRESETS {
            assert!(Script::parse(format).is_ok(), "{name}");
        }
    }
}
