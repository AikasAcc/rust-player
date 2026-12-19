//! Album list: every track of the ordinary playlists, once per file, as a
//! tree whose levels come from a title-format expression. Levels are split
//! at `|` like foobar2000's album list, e.g. `%album artist%|%album%|%title%`;
//! the last level labels the tracks. The tree is built on a worker thread.

use crate::{
    library::{TrackInfo, natural_cmp},
    title_format::{Script, Track},
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver},
};

pub const DEFAULT_FORMAT: &str = "$if2(%album artist%,'Unknown artist')|[%date% - ]$if2(%album%,'Unknown album')|[%tracknumber%. ]%title%";

pub const PRESETS: &[(&str, &str)] = &[
    ("Artist → Album", DEFAULT_FORMAT),
    (
        "Genre → Artist → Album",
        "$if2(%genre%,'No genre')|$if2(%album artist%,'Unknown artist')|[%date% - ]$if2(%album%,'Unknown album')|[%tracknumber%. ]%title%",
    ),
    (
        "Year → Album",
        "$if2(%date%,'No year')|$if2(%album artist%,'Unknown artist') - $if2(%album%,'Unknown album')|[%tracknumber%. ]%title%",
    ),
    ("Artist → Title", "$if2(%artist%,'Unknown artist')|%title%"),
    ("Folder", "%directory%|%filename_ext%"),
];

/// One playlist entry that stands for a file in the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub list: usize,
    pub index: usize,
    pub path: PathBuf,
}

#[derive(Debug, Default)]
pub struct Node {
    pub label: String,
    pub children: Vec<Node>,
    /// Track labels with their entry index, in play order.
    pub leaves: Vec<(String, usize)>,
    /// Tracks below this node, including all descendants.
    pub count: usize,
}

impl Node {
    /// All entries below this node in display order.
    pub fn entries(&self, out: &mut Vec<usize>) {
        for child in &self.children {
            child.entries(out);
        }
        out.extend(self.leaves.iter().map(|(_, entry)| *entry));
    }
}

#[derive(Debug, Default)]
pub struct Tree {
    pub root: Node,
    pub entries: Vec<Entry>,
}

/// Splits at `|` outside quotes, brackets and function arguments.
pub fn split_levels(format: &str) -> Vec<&str> {
    let mut levels = Vec::new();
    let (mut depth, mut quoted, mut start) = (0_i32, false, 0);
    for (at, character) in format.char_indices() {
        match character {
            '\'' => quoted = !quoted,
            '(' | '[' if !quoted => depth += 1,
            ')' | ']' if !quoted => depth -= 1,
            '|' if !quoted && depth <= 0 => {
                levels.push(&format[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    levels.push(&format[start..]);
    levels
}

#[derive(Default)]
struct Builder {
    label: String,
    children: Vec<Builder>,
    index: HashMap<String, usize>,
    leaves: Vec<(Option<u32>, Option<u32>, String, usize)>,
}

impl Builder {
    fn child(&mut self, label: String) -> &mut Builder {
        let next = self.children.len();
        let at = *self.index.entry(label.clone()).or_insert(next);
        if at == next {
            self.children.push(Builder {
                label,
                ..Builder::default()
            });
        }
        &mut self.children[at]
    }

    fn finish(self) -> Node {
        let mut children: Vec<Node> = self.children.into_iter().map(Builder::finish).collect();
        children.sort_by(|a, b| group_cmp(&a.label, &b.label));
        let mut leaves = self.leaves;
        leaves.sort_by(|a, b| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                .then_with(|| label_cmp(&a.2, &b.2))
                .then(a.3.cmp(&b.3))
        });
        let count = leaves.len() + children.iter().map(|child| child.count).sum::<usize>();
        Node {
            label: self.label,
            children,
            leaves: leaves
                .into_iter()
                .map(|(_, _, label, entry)| (label, entry))
                .collect(),
            count,
        }
    }
}

/// Natural order that ignores letter case, then uses it as a tie-break.
fn label_cmp(a: &str, b: &str) -> Ordering {
    natural_cmp(&a.to_lowercase(), &b.to_lowercase()).then_with(|| natural_cmp(a, b))
}

/// Blank and unknown ("?") groups go last; the rest sort naturally.
fn group_cmp(a: &str, b: &str) -> Ordering {
    let unknown = |label: &str| label.trim().is_empty() || label == "?";
    unknown(a).cmp(&unknown(b)).then_with(|| label_cmp(a, b))
}

pub fn build(format: &str, items: Vec<(Entry, TrackInfo)>) -> Result<Tree, String> {
    let format = if format.trim().is_empty() {
        DEFAULT_FORMAT
    } else {
        format
    };
    let scripts = split_levels(format)
        .into_iter()
        .map(Script::parse)
        .collect::<Result<Vec<_>, _>>()?;
    let (leaf, groups) = scripts.split_last().expect("split yields one level");
    let mut root = Builder::default();
    // Only the built-in artist hierarchy prefixes albums with a display
    // year. Explicit year-based grouping keeps each track's actual year.
    let dates = format == DEFAULT_FORMAT || format == PRESETS[1].1;
    let labels = crate::album_labels::Labels::new(items.iter().map(|(_, t)| t), dates);
    for (index, (entry, info)) in items.iter().enumerate() {
        let fields = Track::new(Some(info), &entry.path);
        let heading = labels.fields(info, &fields, dates);
        let mut node = &mut root;
        for script in groups {
            node = node.child(script.format(&heading));
        }
        let mut label = leaf.format(&fields);
        if label.trim().is_empty() {
            label = crate::library::file_title(&entry.path);
        }
        node.leaves.push((info.disc, info.number, label, index));
    }
    Ok(Tree {
        root: root.finish(),
        entries: items.into_iter().map(|(entry, _)| entry).collect(),
    })
}

/// A visible row: a group (with its key) or a track.
pub enum Row<'a> {
    Group {
        depth: usize,
        key: String,
        node: &'a Node,
        open: bool,
    },
    Leaf {
        depth: usize,
        label: &'a str,
        entry: usize,
    },
}

pub fn key_of(parent: &str, label: &str) -> String {
    if parent.is_empty() {
        label.to_owned()
    } else {
        format!("{parent}\u{1f}{label}")
    }
}

/// Rows of all expanded groups, depth first.
pub fn rows<'a>(tree: &'a Tree, expanded: &HashSet<String>) -> Vec<Row<'a>> {
    fn walk<'a>(
        node: &'a Node,
        parent: &str,
        depth: usize,
        expanded: &HashSet<String>,
        out: &mut Vec<Row<'a>>,
    ) {
        for child in &node.children {
            let key = key_of(parent, &child.label);
            let open = expanded.contains(&key);
            out.push(Row::Group {
                depth,
                key: key.clone(),
                node: child,
                open,
            });
            if open {
                walk(child, &key, depth + 1, expanded, out);
            }
        }
        for (label, entry) in &node.leaves {
            out.push(Row::Leaf {
                depth,
                label,
                entry: *entry,
            });
        }
    }
    let mut out = Vec::new();
    walk(&tree.root, "", 0, expanded, &mut out);
    out
}

/// Finds the group with this key.
pub fn find<'a>(tree: &'a Tree, key: &str) -> Option<&'a Node> {
    let mut node = &tree.root;
    for label in key.split('\u{1f}') {
        node = node.children.iter().find(|child| child.label == label)?;
    }
    Some(node)
}

/// What the album list shows and what it is waiting for.
#[derive(Default)]
pub struct State {
    pub open: bool,
    pub tree: Option<Tree>,
    pub error: Option<String>,
    pub expanded: HashSet<String>,
    /// Selected group key or track entry.
    pub selected: Option<Selection>,
    /// Inputs of the current or pending tree, to know when to rebuild.
    pub built_for: Option<(String, u64)>,
    pub pending: Option<Receiver<Result<Tree, String>>>,
    pub custom: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    Group(String),
    Track(usize),
}

impl State {
    pub fn start_build(
        &mut self,
        format: String,
        generation: u64,
        items: Vec<(Entry, TrackInfo)>,
        ctx: &eframe::egui::Context,
    ) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let source = format.clone();
        std::thread::Builder::new()
            .name("album-list".into())
            .spawn(move || {
                let _ = tx.send(build(&source, items));
                ctx.request_repaint();
            })
            .ok();
        self.pending = Some(rx);
        self.built_for = Some((format, generation));
    }

    pub fn finish_build(&mut self) {
        let Some(rx) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(tree)) => {
                self.tree = Some(tree);
                self.error = None;
                self.pending = None;
                // Track positions change with a rebuild; group keys do not.
                if matches!(self.selected, Some(Selection::Track(_))) {
                    self.selected = None;
                }
            }
            Ok(Err(error)) => {
                self.error = Some(error);
                self.pending = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Entries of the selection, in display order.
    pub fn selected_entries(&self, selection: &Selection) -> Vec<usize> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        match selection {
            Selection::Track(entry) => vec![*entry],
            Selection::Group(key) => {
                let mut out = Vec::new();
                if let Some(node) = find(tree, key) {
                    node.entries(&mut out);
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(
        index: usize,
        artist: &str,
        album: &str,
        number: u32,
        title: &str,
    ) -> (Entry, TrackInfo) {
        (
            Entry {
                list: 0,
                index,
                path: PathBuf::from(format!("C:/music/{index}.flac")),
            },
            TrackInfo {
                title: title.into(),
                artist: artist.into(),
                album_artist: artist.into(),
                album: album.into(),
                number: Some(number),
                ..TrackInfo::default()
            },
        )
    }

    #[test]
    fn splits_levels_only_at_top_level_bars() {
        assert_eq!(split_levels("%a%|%b%"), ["%a%", "%b%"]);
        assert_eq!(
            split_levels("'x|y'|$if(%a%,|,b)"),
            ["'x|y'", "$if(%a%,|,b)"]
        );
        assert_eq!(split_levels("%title%"), ["%title%"]);
    }

    #[test]
    fn album_list_merges_guests_and_partial_years_without_losing_track_credits() {
        let mut items = vec![
            item(0, "Band; Guest", "Gray/Grey", 2, "Two"),
            item(1, "Band", "Gray/Grey", 1, "One"),
            item(2, "Other", "Gray/Grey", 1, "Other song"),
        ];
        items[0].1.year = Some(2015);
        let tree = build(DEFAULT_FORMAT, items.clone()).unwrap();
        assert_eq!(tree.root.children.len(), 2);
        let band = &tree.root.children[0];
        assert_eq!(band.label, "Band");
        assert_eq!(band.children.len(), 1);
        assert_eq!(band.children[0].label, "2015 - Gray/Grey");
        assert_eq!(
            band.children[0]
                .leaves
                .iter()
                .map(|(_, i)| *i)
                .collect::<Vec<_>>(),
            [1, 0]
        );
        let by_year = build("%year%|%title%", items.clone()).unwrap();
        assert_eq!(by_year.root.children.len(), 2);
        let credits = build("%album artist%|%album%|%album artist%", items).unwrap();
        assert_eq!(
            credits.root.children[0].children[0].leaves[1].0,
            "Band; Guest"
        );
    }

    #[test]
    fn conflicting_dates_do_not_split_or_misdate_a_release() {
        let mut items = vec![
            item(0, "Band", "Moon", 1, "A"),
            item(1, "Band", "Moon", 2, "B"),
        ];
        items[0].1.year = Some(2001);
        items[1].1.year = Some(2002);
        let tree = build(DEFAULT_FORMAT, items).unwrap();
        let albums = &tree.root.children[0].children;
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].label, "Moon");
    }

    #[test]
    fn groups_by_level_and_orders_tracks_by_number() {
        let tree = build(
            "%album artist%|%album%|%title%",
            vec![
                item(0, "Beta", "Two", 2, "B2"),
                item(1, "Alpha", "One", 2, "A2"),
                item(2, "Alpha", "One", 1, "A1"),
                item(3, "", "Loose", 1, "L"),
                item(4, "Alpha", "Album 10", 1, "X"),
                item(5, "Alpha", "Album 9", 1, "Y"),
                item(6, "aardvark", "Z", 1, "Z"),
            ],
        )
        .unwrap();
        let artists: Vec<_> = tree
            .root
            .children
            .iter()
            .map(|n| n.label.as_str())
            .collect();
        assert_eq!(artists, ["aardvark", "Alpha", "Beta", "?"]);
        let alpha = &tree.root.children[1];
        assert_eq!(alpha.count, 4);
        let albums: Vec<_> = alpha.children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(albums, ["Album 9", "Album 10", "One"]);
        let one: Vec<_> = alpha.children[2]
            .leaves
            .iter()
            .map(|l| l.0.as_str())
            .collect();
        assert_eq!(one, ["A1", "A2"]);
        let mut entries = Vec::new();
        alpha.entries(&mut entries);
        assert_eq!(entries, [5, 4, 2, 1]);
    }

    #[test]
    fn rows_follow_expanded_groups_and_find_resolves_keys() {
        let tree = build(
            "%album artist%|%album%|%title%",
            vec![
                item(0, "Alpha", "One", 1, "A1"),
                item(1, "Beta", "Two", 1, "B1"),
            ],
        )
        .unwrap();
        let mut expanded = HashSet::new();
        assert_eq!(rows(&tree, &expanded).len(), 2);
        expanded.insert("Alpha".to_owned());
        expanded.insert(key_of("Alpha", "One"));
        let rows = rows(&tree, &expanded);
        assert_eq!(rows.len(), 4);
        assert!(matches!(
            rows[2],
            Row::Leaf {
                depth: 2,
                entry: 0,
                ..
            }
        ));
        assert_eq!(find(&tree, &key_of("Alpha", "One")).unwrap().count, 1);
        assert!(find(&tree, "Gamma").is_none());
    }

    #[test]
    fn reports_broken_expressions() {
        assert!(build("%artist%|$if(", Vec::new()).is_err());
        assert!(build("", Vec::new()).is_ok());
    }
}
