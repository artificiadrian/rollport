use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use serde::{Deserialize, Serialize};

/// One attached device, as far as we can see it.
#[derive(Serialize, Clone, PartialEq)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Device {
    Ready {
        udid: String,
        name: String,
        version: String,
    },
    Waiting {
        udid: String,
        need: Need,
    },
}

/// What a person must do before a phone will talk to us. The window gives one
/// instruction for each, so it never guesses one from the wording of an error.
#[derive(Serialize, Clone, PartialEq, Debug)]
#[serde(
    tag = "need",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Need {
    /// The Trust prompt is on the phone and nobody has answered it.
    Trust,
    /// The phone is locked, so it cannot show the Trust prompt.
    Unlock,
    /// Trust was refused. The phone asks again only after a replug.
    Replug,
    /// Something no tap on the phone can answer.
    Failed { reason: String },
}

impl From<String> for Need {
    fn from(reason: String) -> Self {
        Need::Failed { reason }
    }
}

/// What a phone's refusal says, where only words are wanted: a log line, or
/// a file the copy could not fetch. Asked for by name, never by `?`, so a
/// Need is not turned into words by accident.
impl std::fmt::Display for Need {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str(match self {
            Need::Trust => "the iPhone waits for Trust",
            Need::Unlock => "the iPhone is locked",
            Need::Replug => "the iPhone refused trust",
            Need::Failed { reason } => reason,
        })
    }
}

impl Device {
    pub fn udid(&self) -> &str {
        match self {
            Device::Ready { udid, .. } | Device::Waiting { udid, .. } => udid,
        }
    }
}

/// What usbmuxd is telling us. On Windows, missing means no Apple drivers.
pub enum Devices {
    Listed(Vec<Device>),
    Unavailable { reason: String },
}

/// Files to import, and what they are, so the window can say photos and
/// videos rather than files.
#[derive(Serialize, Clone, PartialEq, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    /// Every file the folder gets, each Live Photo's clip and each edit too.
    pub files: usize,
    /// Photos and videos as the Photos app counts them: a photo with its
    /// clip and its edits is one. A clip or an edit whose photo the folder
    /// already has is one of its own.
    pub items: usize,
    /// What they weigh, so the room left on the disk is answered against what
    /// will actually be fetched.
    pub bytes: u64,
    /// The items by kind: a Live Photo video is one whose still is not
    /// here, and an edit whose original is not here is counted in `edits`.
    pub kinds: Counts,
    pub edits: usize,
    /// The newest few items, newest first: what the window shows as prints.
    pub newest: Vec<Print>,
}

/// A file the window shows as a print: its photo, or what it is.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Print {
    pub path: String,
    /// What it is called in the folder: an edit's file on the phone is
    /// always FullSizeRender.
    pub name: String,
    pub kind: Kind,
    pub edit: bool,
}

/// How many prints the window fans out.
const PRINTS: usize = 3;

impl Batch {
    pub fn of<'a>(media: impl IntoIterator<Item = &'a Media>) -> Batch {
        // Each item is what it holds: its photo or video, else its clip,
        // else its edit. The first of the best kind leads.
        let rank = |file: &Media| u8::from(file.rides_along()) + u8::from(file.is_edit());
        let mut items: HashMap<String, &Media> = HashMap::new();
        let (mut files, mut bytes) = (0, 0);
        for file in media {
            files += 1;
            bytes += file.size;
            items
                .entry(file.owner())
                .and_modify(|lead| {
                    if rank(file) < rank(lead) {
                        *lead = file
                    }
                })
                .or_insert(file);
        }
        let mut leads: Vec<&Media> = items.into_values().collect();

        let mut kinds: Counts = Kind::ALL.into_iter().map(|kind| (kind, 0)).collect();
        let mut edits = 0;
        for lead in &leads {
            if lead.is_edit() {
                edits += 1;
            } else {
                *kinds.entry(lead.kind).or_default() += 1;
            }
        }

        leads.sort_by_key(|file| std::cmp::Reverse(file.taken));
        Batch {
            files,
            items: leads.len(),
            bytes,
            kinds,
            edits,
            newest: leads.iter().take(PRINTS).map(|file| file.print()).collect(),
        }
    }
}

/// One file on the phone, as the scan found it.
#[derive(Clone)]
pub struct Media {
    /// Where it is on the phone, and with its size and mtime what the folder
    /// knows it by.
    pub path: String,
    /// What it is called in the folder: its own name on the phone; for an
    /// edit, Apple's name for an edited copy; for an original iCloud keeps on
    /// the phone, the name it had where it was taken.
    pub name: String,
    pub size: u64,
    /// When the file was last written on the phone, as AFC says. Part of what
    /// the folder knows the file by, and nothing else: a photo saved from a
    /// chat, or a whole camera roll moved to a new phone, was written long
    /// after it was taken.
    pub mtime: chrono::NaiveDateTime,
    /// When it was taken, in the zone it was taken in, as the Photos app
    /// shows it. What the file is named and dated with.
    pub taken: chrono::DateTime<chrono::FixedOffset>,
    pub kind: Kind,
    /// In the Photos app's Hidden album, as Photos' record says. A Live
    /// Photo's clip and an edit are hidden with their photo. False when the
    /// record could not be read: then nobody knows.
    pub hidden: bool,
    /// What Photos marked as a favorite at the last scan. Its clip and
    /// edits share the mark, which is never part of the folder's key.
    pub favorite: bool,
}

/// What a file is, as Photos files it. Without Photos' record a file is a
/// photo or a video by its extension, and a Live Photo's clip by its name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Photo,
    /// The still of a Live Photo.
    LivePhoto,
    /// A Live Photo's clip. The two halves rarely share a second, and a pair
    /// is only a pair to other apps while the names match, so the clip is
    /// named and dated with its still: its `taken` is the still's.
    LiveVideo,
    Video,
    Screenshot,
    ScreenRecording,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Photo,
        Kind::LivePhoto,
        Kind::LiveVideo,
        Kind::Video,
        Kind::Screenshot,
        Kind::ScreenRecording,
    ];

    /// What the window and the folder call it. Written in folders: never
    /// change one.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Photo => "photos",
            Kind::LivePhoto => "livePhotos",
            Kind::LiveVideo => "liveVideos",
            Kind::Video => "videos",
            Kind::Screenshot => "screenshots",
            Kind::ScreenRecording => "screenRecordings",
        }
    }

    pub fn named(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// What a file is when only its name says.
    pub fn of(path: &str) -> Kind {
        if matches!(extension(path).as_deref(), Some("mov" | "mp4" | "m4v")) {
            Kind::Video
        } else {
            Kind::Photo
        }
    }
}

/// Where Photos keeps its render of an edited file, under the original's
/// path: /PhotoData/Mutations/DCIM/122APPLE/IMG_2739/Adjustments/.
pub const MUTATIONS: &str = "/PhotoData/Mutations";

impl Serialize for Kind {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self.name())
    }
}

#[cfg(test)]
impl Media {
    /// A file at `path` of the kind its name says, written and taken at `at`
    /// ("2026-09-02 15:04:11") in this computer's zone.
    pub fn at(path: &str, at: &str) -> Media {
        let when = chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M:%S").unwrap();
        Media {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            size: 1,
            mtime: when,
            taken: here(when),
            kind: Kind::of(path),
            hidden: false,
            favorite: false,
        }
    }
}

impl Media {
    /// The file as a print in the window.
    pub fn print(&self) -> Print {
        Print {
            path: self.path.clone(),
            name: self.name.clone(),
            kind: self.kind,
            edit: self.is_edit(),
        }
    }

    pub fn is_live_video(&self) -> bool {
        self.kind == Kind::LiveVideo
    }

    /// The photo or video a file belongs to, as its path without extension:
    /// a Live Photo's clip to its still, an edit to its original.
    pub fn owner(&self) -> String {
        match self
            .path
            .strip_prefix(MUTATIONS)
            .and_then(|rest| rest.split_once("/Adjustments/"))
        {
            Some((original, _)) => original.to_lowercase(),
            None => stem(&self.path),
        }
    }

    /// A file that comes with a photo rather than being one: a Live Photo's
    /// clip, or an edit. The Photos app does not count it, and neither do
    /// the window's numbers.
    pub fn rides_along(&self) -> bool {
        self.is_live_video() || self.is_edit()
    }

    /// Photos' render of an edit, beside its original in the folder. It has
    /// no thumbnail of its own, so it is never one of the prints.
    pub fn is_edit(&self) -> bool {
        self.path.starts_with(MUTATIONS)
    }
}

pub fn extension(path: &str) -> Option<String> {
    path.rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
}

/// The whole path without its extension, so pairing is per folder.
pub fn stem(path: &str) -> String {
    path.rsplit_once('.')
        .map(|(stem, _)| stem.to_lowercase())
        .unwrap_or_else(|| path.to_lowercase())
}

/// Identity is where it lived on the phone, its size, and the whole second it
/// last changed — so moving or renaming the local copy afterwards does not
/// import it again. Whole seconds, because the CLI writes the fraction too.
pub type Key = (String, u64, i64);

pub fn key(file: &Media) -> Key {
    (
        file.path.clone(),
        file.size,
        file.mtime.and_utc().timestamp(),
    )
}

/// The files of this camera roll the folder takes, in the range, and has
/// not taken yet: with no keys, all it takes.
pub fn wanted<'a>(
    media: impl IntoIterator<Item = &'a Media>,
    takes: Takes,
    range: Range,
    keys: &'a HashSet<Key>,
) -> impl Iterator<Item = &'a Media> {
    let today = chrono::Local::now().date_naive();
    media
        .into_iter()
        .filter(move |file| fits(file, takes, range, today))
        .filter(|file| !keys.contains(&key(file)))
}

/// The folder takes the file, and the range holds the day it was taken
/// where it was taken: the day the Photos app shows, and the day the file is
/// named with.
fn fits(file: &Media, takes: Takes, range: Range, today: chrono::NaiveDate) -> bool {
    takes.takes(file) && range.takes(file.taken.date_naive(), today)
}

/// Photos and videos, as `Batch::items` counts them.
fn items<'a>(media: impl IntoIterator<Item = &'a Media>) -> usize {
    media
        .into_iter()
        .map(Media::owner)
        .collect::<HashSet<_>>()
        .len()
}

/// The phone we are on, and its camera roll. Choosing another phone, or this
/// one leaving, takes the roll with it.
pub struct Phone {
    pub udid: String,
    /// None until the phone is ready and a reading starts.
    pub roll: Option<Roll>,
}

/// What the camera roll is waiting for. Photos is read alongside the count,
/// so ReadingPhotos is only seen when the count finishes first.
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Counting,
    ReadingPhotos,
    CheckingEdits,
}

pub enum Roll {
    Reading {
        /// Which reading this is. A walk that has been left behind can still
        /// report before it notices, about a question we have stopped asking.
        ticket: u64,
        phase: Phase,
        seen: usize,
        /// Every photo announced so far: the only ones whose thumbnails may
        /// be served before the walk ends. The last is the one just found,
        /// which the window deals onto its prints while it waits for the count.
        announced: Vec<String>,
        /// Why the last walk failed: a locked phone, or anything else. It is
        /// tried again until one gets through.
        failed: Option<Need>,
    },
    /// Everything worth importing. The window is sent the tally, not the list.
    Done(Walked),
}

/// What a walk of the camera roll found, including what Photos could tell us.
pub struct Walked {
    pub media: Vec<Media>,
    /// Why Photos' record could not be read, when it could not: then
    /// every file is dated by when it was written on the phone, and
    /// Recently Deleted is not known.
    pub undated: Option<String>,
    /// Edits and iCloud originals Photos lists that could not be read.
    /// They are still on the phone, and a later reading may get them.
    pub missed: usize,
    /// Photos can tell us dates without saying which files are favorites.
    pub favorites_available: bool,
}

impl Walked {
    /// Favorites only narrows every count, preview and import. Without
    /// Photos' marks, no file qualifies until the person turns it off.
    fn selected(&self, favorites_only: bool) -> impl Iterator<Item = &Media> {
        self.media
            .iter()
            .filter(move |file| !favorites_only || (self.favorites_available && file.favorite))
    }
}

/// What a copy needs, taken under the lock when it starts.
pub struct Import {
    pub udid: String,
    pub path: PathBuf,
    pub settings: Settings,
    pub media: Vec<Media>,
    pub cancel: Arc<AtomicBool>,
    /// What the report's details start with: what ran, on what.
    pub about: String,
}

/// A reading to start: which phone, and the ticket its answers carry.
pub type Reading = (String, u64);
/// A folder read to start: which folder, and the ticket its answer carries.
pub type FolderReading = (PathBuf, u64);

/// What to start after a change: the camera roll to read, and the folder to read.
#[derive(Default, PartialEq, Debug)]
pub struct Next {
    pub reading: Option<Reading>,
    pub folder: Option<FolderReading>,
}

/// A phone as the app remembers it: a hash of its udid, so the file the app
/// keeps names no phone.
pub fn phone_key(udid: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("rollport phone {udid}"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What a folder names files with until someone says otherwise.
pub fn default_layout() -> String {
    "{taken:%Y-%m-%d_%H-%M-%S}_{name}".to_string()
}

/// `{mtime:…}` is what 0.1.0 and the CLI call `{taken:…}`. The window shows
/// the new name, and the folder keeps the old one, so that 0.1.0 can still
/// open a folder this version made.
pub fn shown(layout: &str) -> String {
    layout.replace("{mtime:", "{taken:")
}

pub fn stored(layout: &str) -> String {
    layout.replace("{taken:", "{mtime:")
}

/// A UTC instant in this machine's zone: the best guess at where a photo was
/// taken when Photos does not say.
pub fn here(utc: chrono::NaiveDateTime) -> chrono::DateTime<chrono::FixedOffset> {
    use chrono::TimeZone;

    chrono::Local.from_utc_datetime(&utc).fixed_offset()
}

/// A date, printed by a format string we did not write. chrono panics rather
/// than erring on a specifier it cannot parse, and this runs inside the lock
/// that every other thread needs, so a bad layout would take the app with it.
fn formatted(taken: chrono::NaiveDateTime, format: &str) -> String {
    use chrono::format::{Item, StrftimeItems};
    use std::fmt::Write;

    let items: Vec<Item> = StrftimeItems::new(format).collect();

    if items.iter().any(|item| matches!(item, Item::Error)) {
        return String::new();
    }

    // %z and its kin parse cleanly and then ask a naive time for an offset it
    // does not have. chrono answers with a formatting error, and `to_string`
    // turns that into a panic, so the printing is done where the error can be
    // caught rather than where it can only be raised.
    let mut out = String::new();

    match write!(out, "{}", taken.format_with_items(items.into_iter())) {
        Ok(()) => out,
        Err(_) => String::new(),
    }
}

/// One piece of a layout: text as it stands, or what is between braces.
#[derive(PartialEq, Debug)]
enum Token<'a> {
    Text(&'a str),
    Name,
    /// `{taken:…}`, or `{mtime:…}` as 0.1.0 wrote it: the date format.
    Taken(&'a str),
    /// Anything else between braces, which prints nothing.
    Unknown,
}

/// A layout in pieces. A brace never closed is text.
fn tokens(layout: &str) -> impl Iterator<Item = Token<'_>> {
    let mut rest = layout;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let open = rest.find('{').unwrap_or(rest.len());
        let close = rest.find('}').filter(|_| open == 0);
        let (token, after) = match close {
            Some(close) => {
                let token = match rest[1..close].split_once(':') {
                    Some(("taken" | "mtime", format)) => Token::Taken(format),
                    None if &rest[1..close] == "name" => Token::Name,
                    _ => Token::Unknown,
                };
                (token, close + 1)
            }
            // A brace that never closes, and the text before it.
            None if open == 0 => (Token::Text(rest), rest.len()),
            None => (Token::Text(&rest[..open]), open),
        };
        rest = &rest[after..];
        Some(token)
    })
}

/// A file's name in the folder: the layout with its name and the time it was
/// taken filled in, cut to fit the disk.
pub fn render(layout: &str, name: &str, taken: chrono::NaiveDateTime) -> String {
    fit(spelled(layout, name, taken))
}

/// The same, before any cut.
fn spelled(layout: &str, name: &str, taken: chrono::NaiveDateTime) -> String {
    tokens(layout)
        .map(|token| match token {
            Token::Text(text) => text.to_string(),
            Token::Name => name.to_string(),
            Token::Taken(format) => formatted(taken, format),
            Token::Unknown => String::new(),
        })
        .collect()
}

/// A file name, the last part of a path, at most this many bytes. Disks take
/// 255, counted in bytes or UTF-16 units, which UTF-8 bytes never undercount;
/// the rest is room for the `_2` that `claim` adds to a name already taken.
const NAME_BYTES: usize = 240;

/// The name's last part cut to fit the disk, keeping its extension and the
/// start, where the layout puts the date. The same name always gives the same
/// cut, so a second run finds the file the first one wrote. An original from
/// elsewhere can carry a name far longer than a camera's.
fn fit(mut rendered: String) -> String {
    let start = rendered.rfind('/').map_or(0, |slash| slash + 1);
    let last = rendered.split_off(start);
    // An extension is a short tail, such as .HEIC; a long one is part of
    // the name, and is cut with it.
    let dot = last
        .rfind('.')
        .filter(|&dot| dot > 0 && last.len() - dot <= 16);
    let (stem, extension) = last.split_at(dot.unwrap_or(last.len()));

    // Decided on the stem with room for any extension, and cut to one
    // length, so a Live Photo's .HEIC and .MOV keep one stem. An extension is
    // at most 16 bytes.
    let mut end = NAME_BYTES - 16;
    if stem.len() <= end {
        rendered.push_str(&last);
        return rendered;
    }
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    // Windows refuses a name that ends in a space or a dot.
    rendered.push_str(stem[..end].trim_end_matches([' ', '.']));
    rendered.push_str(extension);
    rendered
}

/// How far back this run reaches. `Last` keeps counting from today, so "the
/// last 30 days" still means that after midnight; `Between` is two fixed days,
/// because a range you typed should not move under you.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(
    tag = "range",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Range {
    Everything,
    Last {
        days: u32,
    },
    Between {
        from: chrono::NaiveDate,
        to: chrono::NaiveDate,
    },
}

impl Range {
    /// Whether the range holds this day, counted from `today`.
    pub fn takes(&self, day: chrono::NaiveDate, today: chrono::NaiveDate) -> bool {
        match self {
            Range::Everything => true,
            // Seven days ending today is today and the six before it. Counting
            // back a full seven from today would take eight.
            // Subtracting a span from a date panics on overflow rather than
            // erring, and this runs inside the lock every other thread needs.
            // A range that reaches past the start of time reaches everything.
            Range::Last { days } => {
                let back = chrono::Duration::days(days.saturating_sub(1).into());

                today
                    .checked_sub_signed(back)
                    .is_none_or(|first| day >= first)
            }
            Range::Between { from, to } => day >= *from && day <= *to,
        }
    }
}

/// The kinds of file a folder takes in. A file Photos does not describe is a
/// photo or a video.
///
/// It travels with the folder, because it decides what ends up in there and it
/// means the same thing every time it is read. A date range does not: "the last
/// seven days" is a different week tomorrow, which is why that one is never
/// written down.
///
/// The short clip with each Live Photo is part of a picture rather than a
/// film of its own, and most of what a camera roll weighs. It is taken only
/// with the Live Photos themselves.
///
/// Beside the kinds, whether it takes the photos and videos of the Hidden
/// album, of any kind. Somebody hid them from whoever looks at the iPhone, so
/// a folder leaves them there until it is told otherwise: one that has never
/// said, from before this was asked, does too.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Takes(u8);

/// The bit past every kind's that says the Hidden album is taken.
const HIDDEN: u8 = 1 << 7;
/// How the folder and the window write it, among the kinds.
const HIDDEN_NAME: &str = "hidden";

impl Takes {
    /// What a new folder takes, and one that has never said: every kind, and
    /// nothing from the Hidden album.
    pub const EVERYTHING: Takes = Takes((1 << Kind::ALL.len()) - 1);

    pub fn hidden(self) -> bool {
        self.0 & HIDDEN != 0
    }

    pub fn with_hidden(self, hidden: bool) -> Takes {
        Takes(if hidden {
            self.0 | HIDDEN
        } else {
            self.0 & !HIDDEN
        })
    }

    pub fn of(kinds: impl IntoIterator<Item = Kind>) -> Takes {
        Takes(
            kinds
                .into_iter()
                .fold(0, |bits, kind| bits | 1 << kind as u8),
        )
    }

    pub fn kinds(self) -> impl Iterator<Item = Kind> {
        Kind::ALL.into_iter().filter(move |kind| self.has(*kind))
    }

    fn has(self, kind: Kind) -> bool {
        self.0 & 1 << kind as u8 != 0
    }

    pub fn takes(&self, file: &Media) -> bool {
        self.has(file.kind)
            && (file.kind != Kind::LiveVideo || self.has(Kind::LivePhoto))
            && (!file.hidden || self.hidden())
    }

    /// One that takes nothing is no answer: an import of it would do nothing.
    pub fn any(&self) -> bool {
        self.kinds().any(|kind| kind != Kind::LiveVideo)
    }

    /// The names of what it takes: its kinds, and `hidden` when it takes the
    /// Hidden album.
    fn names(self) -> impl Iterator<Item = &'static str> {
        self.kinds()
            .map(Kind::name)
            .chain(self.hidden().then_some(HIDDEN_NAME))
    }

    /// How the folder writes it down. A version from before the Hidden album
    /// was asked passes over the word it does not know.
    pub fn stored(&self) -> String {
        self.names().collect::<Vec<_>>().join(",")
    }

    /// How it reads it back, from the folder's `kinds`. One that names no
    /// kind we know takes every kind, as a new folder does.
    pub fn read(stored: &str) -> Takes {
        let takes = Takes::of(stored.split(',').filter_map(Kind::named));
        let takes = if takes.any() {
            takes
        } else {
            Takes::EVERYTHING
        };
        takes.with_hidden(stored.split(',').any(|name| name == HIDDEN_NAME))
    }

    /// What a folder says under `takes`, the key before `kinds`: one of the
    /// three answers 0.1.0 wrote, which take the same files now, or a list as
    /// the first build of 0.2.0 wrote there. It is kept apart from `kinds`,
    /// where a lone `photos` means only photos, and left as it was, so 0.1.0
    /// still reads its own answer.
    pub fn read_0_1_0(stored: &str) -> Takes {
        match stored {
            "noLiveVideos" => Takes::read("photos,livePhotos,videos,screenshots,screenRecordings"),
            "photos" => Takes::read("photos,livePhotos,screenshots"),
            "videos" => Takes::read("videos,screenRecordings"),
            _ => Takes::read(stored),
        }
    }
}

/// The window gets what a folder takes as a list of names, as the folder
/// writes them, and answers with one.
impl Serialize for Takes {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(self.names())
    }
}

impl<'de> Deserialize<'de> for Takes {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(from)?;
        let mut kinds = Vec::new();
        for name in &names {
            match Kind::named(name) {
                Some(kind) => kinds.push(kind),
                None if name == HIDDEN_NAME => {}
                None => return Err(serde::de::Error::custom(format!("no kind {name}"))),
            }
        }
        Ok(Takes::of(kinds).with_hidden(names.iter().any(|name| name == HIDDEN_NAME)))
    }
}

/// A path as it should be read: `~/Pictures/Camera`, not the whole thing.
/// Git Bash sets HOME to somewhere else on Windows, so the home is asked of
/// the system, and the separator is the system's.
pub fn shorten(path: &std::path::Path) -> String {
    match std::env::home_dir()
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) => std::path::Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// The names Windows keeps for itself, whatever follows the first dot.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    RESERVED.contains(&stem.to_ascii_uppercase().as_str())
}

/// A character no file name on Windows may hold.
fn unportable(c: char) -> bool {
    c < ' ' || r#"<>:"|?*\"#.contains(c)
}

/// A file's own name, made one any folder can hold. The camera names its
/// files IMG_0001.HEIC, but an original iCloud Photos keeps on the phone has
/// the name it had where it came from: `what?.jpg`, `2024:05:01 party.jpg`,
/// `a/b.jpg`. Each character `check_name` refuses becomes `_`. A slash goes
/// too: this is one file's name, and folders are the layout's to make. Empty
/// when nothing of the name is left.
pub fn portable(name: &str) -> String {
    let mut made: String = name
        .chars()
        .map(|c| if unportable(c) || c == '/' { '_' } else { c })
        .collect();

    made.truncate(made.trim_end_matches([' ', '.']).len());

    if made.trim().is_empty() {
        return String::new();
    }
    if reserved(&made) {
        made.insert(0, '_');
    }

    made
}

/// A name the folder can hold: something, and something under the folder
/// itself. `/Users/me/{name}` and `../{name}` would put photos where the folder
/// cannot account for them.
///
/// And a name Windows can hold, on every machine: the folder keeps its layout
/// when it moves, so `15:04_IMG_0001.HEIC` named on a Mac is a folder Windows
/// cannot sync into. These are the CLI's rules.
pub fn check_name(rendered: &str) -> Result<(), &'static str> {
    use std::path::{Component, Path};

    let portable = |part: &str| {
        !part.ends_with([' ', '.']) && !part.chars().any(unportable) && !reserved(part)
    };

    // Asked first: `..` is also a name Windows cannot hold, and "out of the
    // folder" is the answer that says what is wrong with it.
    if rendered.trim().is_empty()
        || rendered.ends_with('/')
        || !Path::new(rendered)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("The pattern must name a file inside this folder.");
    }

    if !rendered.split('/').all(portable) {
        return Err(
            "This name would not work on Windows. Leave out < > : \" | ? * \\ and names like CON.",
        );
    }

    Ok(())
}

/// The same question asked of a layout before any file is named with it, plus
/// the two the CLI learned to ask. A pattern without {name} gives every file
/// the same name, and nine thousand photos land as _1 to _9000. A date format
/// that prints nothing is a token that vanishes without saying so. The answer
/// is the first reason that applies, in words the window shows as they are.
pub fn check_layout(layout: &str) -> Result<(), &'static str> {
    let tokens: Vec<Token> = tokens(layout).collect();

    // Asked of the pieces, not of what prints: a literal IMG_0001.HEIC
    // prints the example's name and names every file the same.
    if !tokens.contains(&Token::Name) {
        return Err("Add {name}. Without it, every file gets the same name.");
    }

    // Anything else between braces prints nothing: `{mtime}_{name}` would
    // name every file `_IMG_0001.HEIC`.
    if tokens.contains(&Token::Unknown) {
        return Err("Only {name} and {taken:…} work between braces.");
    }

    let silent = tokens.iter().any(
        |token| matches!(token, Token::Taken(format) if formatted(specimen(), format).is_empty()),
    );
    if silent {
        return Err("A {taken:…} in this pattern gives no date. Use codes like %Y, %m and %d.");
    }

    // Cut to fit, a camera's name would be cut too. `fit` cuts only the
    // file's own name; a folder's name longer than a disk holds fails every
    // file.
    let printed = spelled(layout, "IMG_0001.HEIC", specimen());
    if fit(printed.clone()) != printed || printed.split('/').any(|part| part.len() > NAME_BYTES) {
        return Err("This pattern makes names too long for a disk. Use a shorter one.");
    }

    check_name(&printed)
}

/// The instant a layout is spelled against when there is no file to spell.
fn specimen() -> chrono::NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(2026, 9, 2)
        .and_then(|day| day.and_hms_opt(15, 4, 11))
        .unwrap_or_default()
}

/// Enough to answer "how long is this going to take".
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// Photos and videos, counted as `Batch::items` counts them.
    pub done: usize,
    pub total: usize,
    pub bytes: u64,
    pub total_bytes: u64,
    /// Seconds left, at a rate that leans on the recent past. None until a
    /// rate is worth quoting.
    pub eta: Option<u64>,
    /// The file that landed last: what the window deals onto its prints, at
    /// its own pace. Never a file that rides along.
    pub latest: Option<Print>,
}

impl Report {
    /// A run that ended before a file moved.
    pub fn ended(udid: &str, end: End) -> Report {
        Report {
            imported: 0,
            bytes: 0,
            seconds: 0,
            end,
            trouble: None,
            newest: Vec::new(),
            udid: udid.to_string(),
            name: String::new(),
            details: String::new(),
        }
    }
}

/// What could not be copied: every file left on the phone, by its own name,
/// with what it said, and never none. The window is told how many and the
/// first; the rest are for Copy details and the log. A name is empty when a
/// worker crashed before it could say which file it was on.
#[derive(Clone)]
pub struct Trouble(pub Vec<(String, String)>);

impl Serialize for Trouble {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let (name, reason) = self
            .0
            .first()
            .map_or(("", ""), |(name, reason)| (name.as_str(), reason.as_str()));
        let mut out = serializer.serialize_struct("Trouble", 3)?;
        out.serialize_field("failed", &self.0.len())?;
        out.serialize_field("name", name)?;
        out.serialize_field("reason", reason)?;
        out.end()
    }
}

/// The import while it runs, then what it did. Stop is the only action a
/// running copy takes, through its cancel flag.
#[derive(Serialize, Clone)]
#[serde(tag = "run", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Run {
    Copying {
        #[serde(flatten)]
        progress: Progress,
        #[serde(skip)]
        cancel: Arc<AtomicBool>,
        /// The phone's name, for the report: the phone may have left by the
        /// time the report lands.
        #[serde(skip)]
        name: String,
    },
    Finished(Report),
}

/// What a run did, and how it ended.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub imported: usize,
    /// What was actually fetched, and how long it took to fetch it.
    pub bytes: u64,
    pub seconds: u64,
    #[serde(flatten)]
    pub end: End,
    /// One bad file does not end a run; it is reported at the end of it.
    pub trouble: Option<Trouble>,
    /// What it did, as text a person pastes into a report of a problem: on
    /// what, how it ended, and every file it left on the phone.
    pub details: String,
    /// The newest few it copied: the report's prints.
    pub newest: Vec<Print>,
    /// The phone it copied from. Its Continue is only for that phone, and its
    /// prints are that phone's.
    pub udid: String,
    /// That phone's name, so a report waiting for it can ask for it by name
    /// once it has left.
    pub name: String,
}

/// What a run's details start with: what ran, on what, and where the dates
/// came from.
fn about(ios: &str, undated: Option<&str>) -> String {
    let dates = match undated {
        None => "from Photos".to_string(),
        Some(reason) => format!("from the files, as Photos could not be read: {reason}"),
    };
    format!(
        "Rollport {} on {} {}, iPhone with iOS {ios}\nDates: {dates}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

impl Report {
    /// The report with its details, after `about`.
    pub fn described(self, about: &str) -> Report {
        use std::fmt::Write;

        let ended = match &self.end {
            End::Done => "done".to_string(),
            End::Stopped => "stopped".to_string(),
            End::Full => "the disk was full".to_string(),
            End::Unplugged => "the iPhone was unplugged".to_string(),
            End::Busy => "another import was writing into the folder".to_string(),
            End::Failed { reason } => format!("failed: {reason}"),
        };
        let failures = self.trouble.as_ref().map_or(&[][..], |trouble| &trouble.0);

        let mut details = format!(
            "{about}Ended: {ended}\nImported: {}\nNot copied: {}\n",
            self.imported,
            failures.len(),
        );
        for (name, reason) in failures {
            let name = if name.is_empty() { "a file" } else { name };
            let _ = writeln!(details, "  {name}: {reason}");
        }

        Report { details, ..self }
    }
}

#[derive(Serialize, Clone)]
#[serde(tag = "end", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum End {
    Done,
    Stopped,
    /// Stopped before the next file would leave the disk too full.
    Full,
    /// The phone left during the copy.
    Unplugged,
    /// Another import holds the folder. Nothing went wrong: it waits.
    Busy,
    Failed {
        reason: String,
    },
}

/// What a folder says about itself, read out of its own rollport-library.db. These are the
/// folder's answers, so they travel with it.
#[derive(Clone)]
pub struct FolderFacts {
    /// Every file it has taken. Empty for a folder that is not a library.
    pub keys: HashSet<Key>,
    /// When it last took anything, in seconds. None until it has.
    pub last: Option<i64>,
    /// Room an import may use on the disk the folder sits on.
    pub free: u64,
    /// The folder is on a network drive.
    pub network: bool,
    pub settings: Settings,
}

/// The folder's own answers about importing: what the person set, and
/// rollport-library.db's once it has imported.
#[derive(Clone)]
pub struct Settings {
    pub layout: String,
    pub takes: Takes,
}

/// One choice saved with a folder.
pub enum Setting {
    Layout(String),
    Takes(Takes),
}

/// What a new library starts with.
impl Default for Settings {
    fn default() -> Settings {
        Settings {
            layout: default_layout(),
            takes: Takes::EVERYTHING,
        }
    }
}

/// Where photos go, and how far we have got with it. A folder's own answers
/// cannot be spelled before it has given them, so they live inside the one
/// variant that has them rather than being defaulted everywhere else.
pub enum Folder {
    /// The folder offered and not yet taken: `~/Pictures/iPhone`, where the
    /// system has a Pictures folder, or one picked or dropped since.
    Unset { suggested: Option<PathBuf> },
    /// Chosen, and being read.
    Opening(PathBuf),
    /// Chosen, and unusable. We say so rather than calling it empty.
    Broken { path: PathBuf, reason: String },
    /// Read, with what it holds and says about itself.
    Known { path: PathBuf, facts: FolderFacts },
}

impl Folder {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Folder::Unset { .. } => None,
            Folder::Opening(path) | Folder::Broken { path, .. } | Folder::Known { path, .. } => {
                Some(path)
            }
        }
    }

    pub fn facts(&self) -> Option<&FolderFacts> {
        match self {
            Folder::Known { facts, .. } => Some(facts),
            _ => None,
        }
    }
}

/// The same thing, as the window is shown it.
#[derive(Serialize, Clone)]
#[serde(
    tag = "folder",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FolderView {
    Unset {
        suggested: Option<String>,
    },
    Opening {
        path: String,
    },
    Broken {
        path: String,
        reason: String,
    },
    /// Read, with what it holds and says about itself.
    Known {
        path: String,
        /// Files here were named with the layout, so it cannot change.
        frozen: bool,
        last_import: Option<i64>,
        free: u64,
        network: bool,
        /// What it names files with.
        layout: String,
        /// What the layout names a photo, so a pattern of your own shows
        /// what it does before the first import freezes it.
        example: String,
        takes: Takes,
    },
}

/// The chosen phone's camera roll, as the window is shown it.
#[derive(Serialize, Clone)]
#[serde(
    tag = "roll",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RollView {
    Reading {
        phase: Phase,
        seen: usize,
        /// The photo just found, by path on the phone.
        latest: Option<String>,
        failed: Option<Need>,
    },
    Done {
        /// What the folder takes and the range let through. Its newest are
        /// the prints of a screen with nothing new.
        all: Batch,
        /// Those of them the folder has never taken.
        new: Batch,
        /// The files are dated by when they were written on the phone.
        undated: bool,
        /// A missing mark in Photos is different from no favorites.
        favorites_available: bool,
        /// Edits and iCloud originals that could not be read: Up to date
        /// cannot be said while they may be on the phone.
        missed: usize,
        /// New files of each kind in the range, whatever the folder takes:
        /// what each choice under Media types would add. Edits are counted
        /// with their photo.
        counts: Counts,
        /// New photos and videos of the kinds the folder takes that are in
        /// the Hidden album, whether it takes them or not.
        hidden: usize,
    },
}

/// The date ranges Options offers, in its order: anything else is two dates.
const PRESETS: [Range; 4] = [
    Range::Everything,
    Range::Last { days: 7 },
    Range::Last { days: 30 },
    Range::Last { days: 365 },
];

/// A range Options offers, with the new photos and videos the folder takes in
/// it, as `Batch::items` counts them, once the camera roll is read.
#[derive(Serialize, Clone)]
pub struct Preset {
    pub range: Range,
    pub items: Option<usize>,
}

/// How many files of each kind; every kind is there, also at zero.
pub type Counts = std::collections::BTreeMap<Kind, usize>;

/// An edit comes with its photo, under the photo's kind.
pub fn counts<'a>(media: impl IntoIterator<Item = &'a Media>) -> Counts {
    let mut counts: Counts = Kind::ALL.into_iter().map(|kind| (kind, 0)).collect();
    for file in media.into_iter().filter(|file| !file.is_edit()) {
        *counts.entry(file.kind).or_default() += 1;
    }
    counts
}

/// Where the photos come from. It changes on its own — phones attach while you
/// are choosing a folder — so it is one field of the view, not the shape of it.
#[derive(Serialize, Clone)]
#[serde(
    tag = "source",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Source {
    /// usbmuxd is not answering. On Windows, that means no Apple drivers.
    Unavailable { reason: String },
    /// Nothing is plugged in.
    Missing,
    Listed {
        /// Every attached device, for the source menu.
        devices: Vec<Device>,
        /// The one the window is about. None while a copy winds down or a
        /// report waits for a phone that is not among them.
        chosen: Option<Device>,
    },
}

/// What the window is shown, derived from the state. The window works out
/// what to show from these facts in `screen(flow)`.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub source: Source,
    pub folder: FolderView,
    pub roll: Option<RollView>,
    pub run: Option<Run>,
    /// The date range belongs to the run. Only favorites lasts until quit.
    pub range: Range,
    pub favorites_only: bool,
    pub presets: Vec<Preset>,
    pub updates: Updates,
}

/// Whether the app looks for a newer Rollport as it opens, and the one it
/// found.
#[derive(Serialize, Clone)]
pub struct Updates {
    pub check: bool,
    pub newer: Option<Newer>,
}

/// A newer Rollport than this one, and how far it is. The update itself, which
/// downloads and installs, is kept beside the state: these are only facts.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Newer {
    pub version: String,
    #[serde(flatten)]
    pub stage: Stage,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
#[serde(
    tag = "stage",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Stage {
    /// Waits for a click, which downloads and installs it.
    Offered,
    /// Bytes so far, and of how many when the server says. Its answers carry
    /// the ticket, so those of a download that was cancelled are dropped.
    Downloading {
        got: u64,
        total: Option<u64>,
        #[serde(skip)]
        ticket: u64,
    },
    /// The app restarts after it.
    Installing,
    /// The download failed, say for want of a connection: why.
    Retry { reason: String },
    /// To fetch by hand from the download page: a copy that was not
    /// installed, such as the portable .exe, or one that could not install
    /// the update, and why. Trying again would fail the same way.
    Manual { reason: Option<String> },
}

pub struct State {
    /// What usbmuxd says is plugged in. Only the watcher writes it.
    pub devices: Devices,
    /// Always a listed phone: one that leaves is dropped.
    pub phone: Option<Phone>,
    pub run: Option<Run>,
    pub folder: Folder,
    pub range: Range,
    pub favorites_only: bool,
    /// The folder each phone imports into, by `phone_key`. Taking a phone
    /// opens its folder; one never seen is offered the folder in use.
    pub folders: HashMap<String, PathBuf>,
    pub update: Option<Newer>,
    /// Whether the app looks for a newer Rollport as it opens.
    pub check_updates: bool,
    /// The last ticket handed out. Only changed under the lock, like the rest.
    tickets: u64,
    /// The ticket of the one folder read whose answer may still land.
    folder_ticket: Option<u64>,
    /// The folder in use was chosen by hand while no phone was in use: the
    /// next phone taken imports there, not into the folder it had.
    picked: bool,
}

impl State {
    /// Nothing plugged in, nothing counted: the folder to suggest, the one in
    /// use when the app last closed, which is opened, the folder each phone
    /// imports into, and whether to look for updates, as the app remembers
    /// them.
    pub fn new(
        suggested: Option<PathBuf>,
        destination: Option<PathBuf>,
        folders: HashMap<String, PathBuf>,
        check_updates: bool,
    ) -> State {
        State {
            devices: Devices::Listed(Vec::new()),
            phone: None,
            run: None,
            folder: match destination {
                Some(path) => Folder::Opening(path),
                None => Folder::Unset { suggested },
            },
            range: Range::Everything,
            favorites_only: false,
            folders,
            update: None,
            check_updates,
            tickets: 0,
            folder_ticket: None,
            picked: false,
        }
    }

    /// A newer Rollport was found. One this copy cannot install is fetched by
    /// hand. An offer already there, or one that failed, stays as it is;
    /// answers whether this one is taken.
    pub fn found(&mut self, version: String, installs_itself: bool) -> bool {
        if self.update.is_some() {
            return false;
        }
        self.update = Some(Newer {
            version,
            stage: if installs_itself {
                Stage::Offered
            } else {
                Stage::Manual { reason: None }
            },
        });
        true
    }

    /// Download the offered update, or the one to try again. Answers the
    /// ticket its answers carry. Never during a copy: the install would end it.
    pub fn start_download(&mut self) -> Option<u64> {
        if self.copying() {
            return None;
        }
        if !matches!(
            self.update.as_ref()?.stage,
            Stage::Offered | Stage::Retry { .. }
        ) {
            return None;
        }
        let ticket = self.ticket();
        self.update.as_mut()?.stage = Stage::Downloading {
            got: 0,
            total: None,
            ticket,
        };
        Some(ticket)
    }

    /// The download with this ticket is still wanted.
    pub fn fetching(&self, ticket: u64) -> bool {
        matches!(
            self.update,
            Some(Newer { stage: Stage::Downloading { ticket: t, .. }, .. }) if t == ticket
        )
    }

    /// How far the download is.
    pub fn downloading(&mut self, ticket: u64, bytes: u64, of: Option<u64>) {
        if let Some(Newer {
            stage:
                Stage::Downloading {
                    got,
                    total,
                    ticket: t,
                },
            ..
        }) = &mut self.update
            && *t == ticket
        {
            *got = bytes;
            *total = of;
        }
    }

    /// Stop the download: the update is offered again, and the download sees
    /// that nobody waits for its ticket.
    pub fn cancel_update(&mut self) {
        if let Some(newer) = &mut self.update
            && matches!(newer.stage, Stage::Downloading { .. })
        {
            newer.stage = Stage::Offered
        }
    }

    /// The download failed: why, to try again.
    pub fn download_failed(&mut self, ticket: u64, reason: &str) {
        if self.fetching(ticket)
            && let Some(newer) = &mut self.update
        {
            newer.stage = Stage::Retry {
                reason: reason.into(),
            }
        }
    }

    /// The download is done: true to install now, which restarts the app.
    pub fn downloaded(&mut self, ticket: u64) -> bool {
        if !self.fetching(ticket) {
            return false;
        }
        if let Some(newer) = &mut self.update {
            newer.stage = Stage::Installing;
        }
        true
    }

    /// The install failed. It would fail again, so the download page is offered.
    pub fn install_failed(&mut self) {
        if let Some(newer) = &mut self.update {
            newer.stage = Stage::Manual {
                reason: Some("Could not install".into()),
            }
        }
    }

    /// Look for a newer Rollport as the app opens, or not. Answers whether to
    /// look now: turned on, with none known yet.
    pub fn set_update_check(&mut self, check: bool) -> bool {
        self.check_updates = check;
        check && self.update.is_none()
    }

    /// A number no answer has carried before.
    fn ticket(&mut self) -> u64 {
        self.tickets += 1;
        self.tickets
    }

    /// Offer a picked or dropped folder, not yet taken: Use this folder takes
    /// it. False once a folder is in use; then a pick takes it at once.
    pub fn offer_destination(&mut self, path: PathBuf) -> bool {
        match &mut self.folder {
            Folder::Unset { suggested } => {
                *suggested = Some(path);
                true
            }
            _ => false,
        }
    }

    /// Where photos go. Answers the folder to read, if it must be read: one we
    /// already know needs no second read, and one that broke may be fixed.
    /// With a phone in use, the folder becomes that phone's. With none — a
    /// report that waited for its phone, put away by this choice — a ready
    /// phone is taken, and the folder is its.
    pub fn choose_destination(&mut self, path: PathBuf) -> Next {
        if !self.act() {
            return Next::default();
        }
        let folder = self.choose(path);
        self.then(folder)
    }

    fn choose(&mut self, path: PathBuf) -> Option<PathBuf> {
        // Its own folder is set aside: this one was chosen.
        self.take_ready();

        match &self.phone {
            Some(phone) => {
                self.folders.insert(phone_key(&phone.udid), path.clone());
            }
            None => self.picked = true,
        }

        if matches!(&self.folder, Folder::Known { path: on, .. } if *on == path) {
            return None;
        }

        self.folder = Folder::Opening(path.clone());
        Some(path)
    }

    /// How far back to reach, for this run only.
    /// Two days typed the wrong way round are the days between them: the
    /// date fields do not stop a typed date.
    pub fn set_range(&mut self, range: Range) {
        if self.act() {
            self.range = match range {
                Range::Between { from, to } if from > to => Range::Between { from: to, to: from },
                range => range,
            }
        }
    }

    /// Limit imports to favorites for this session, using each phone's own marks.
    pub fn set_favorites_only(&mut self, enabled: bool) {
        if self.act() {
            self.favorites_only = enabled;
        }
    }

    /// The folder a setting is saved into, none when there is nothing to save,
    /// or why the folder cannot take it.
    pub fn folder_for(&self, setting: &Setting) -> Result<Option<PathBuf>, &'static str> {
        if self.busy() {
            return Ok(None);
        }

        let Folder::Known { path, facts } = &self.folder else {
            return Ok(None);
        };

        match setting {
            Setting::Layout(layout) => {
                check_layout(layout)?;
                if !facts.keys.is_empty() {
                    return Err("Files here are already named this way.");
                }
            }
            Setting::Takes(takes) if !takes.any() => return Ok(None),
            Setting::Takes(_) => {}
        }

        Ok(Some(path.clone()))
    }

    /// A setting is on disk: the folder holds it now, if we are still on it,
    /// and a finished report is put away, as `act` does.
    pub fn setting_saved(&mut self, destination: &Path, setting: Setting) {
        let Folder::Known { path, facts } = &mut self.folder else {
            return;
        };
        if path != destination {
            return;
        }

        match setting {
            Setting::Layout(layout) => facts.settings.layout = shown(&layout),
            Setting::Takes(takes) => facts.settings.takes = takes,
        }
        self.run = None;
    }

    /// What usbmuxd said. A phone that has left takes its camera roll with it,
    /// so plugging it back in reads it again instead of showing the old
    /// answer, or the old failure, for ever.
    pub fn heard(&mut self, devices: Devices) -> Next {
        self.devices = devices;

        if self
            .phone
            .as_ref()
            .is_some_and(|phone| self.listed(&phone.udid).is_none())
        {
            // A copy is always of this phone, so it has just left with its
            // workers still reading it. Each would spend every attempt and a
            // timeout on every file that is left: an hour of a progress bar
            // that cannot finish.
            self.stop();
            self.phone = None;
        }

        self.then(None)
    }

    /// Commit the pick. A phone that is not listed, or is already the one we
    /// are on, changes nothing.
    pub fn choose_device(&mut self, udid: String) -> Next {
        if !self.act() || self.listed(&udid).is_none() || self.on(&udid) {
            return Next::default();
        }

        let folder = self.take(udid);
        self.then(folder)
    }

    /// What to start after a change: a ready phone taken when there is none,
    /// with its folder, else `folder`; and the reading that is due.
    fn then(&mut self, folder: Option<PathBuf>) -> Next {
        let folder = self.take_ready().or(folder);
        Next {
            reading: self.start_reading(),
            folder: folder.map(|path| self.start_folder_reading(path)),
        }
    }

    /// A read of the folder to start. Only the newest one lands: an older read
    /// may have seen the folder before a copy or a save changed it.
    pub fn start_folder_reading(&mut self, path: PathBuf) -> FolderReading {
        let ticket = self.ticket();
        self.folder_ticket = Some(ticket);
        (path, ticket)
    }

    /// What a folder read found, dropped when a newer read or a copy came since.
    pub fn folder_read(
        &mut self,
        (path, ticket): FolderReading,
        read: Result<FolderFacts, String>,
    ) {
        if self.folder_ticket == Some(ticket) {
            self.folder_ticket = None;
            self.land_folder(&path, read);
        }
    }

    /// From now on we are on this phone, and on its folder. A phone never
    /// imported is offered the folder in use, unless no phone has a folder
    /// yet: then the folder in use is everybody's.
    /// Answers the folder to read.
    fn take(&mut self, udid: String) -> Option<PathBuf> {
        // Only the report of this phone carries its date range on into Continue.
        if !matches!(&self.run, Some(Run::Finished(report)) if report.udid == udid) {
            self.range = Range::Everything;
        }

        let key = phone_key(&udid);
        // A folder chosen by hand a moment ago is this phone's from now on.
        if std::mem::take(&mut self.picked)
            && let Some(path) = self.folder.path()
        {
            self.folders.insert(key.clone(), path.to_path_buf());
        }
        let known = self.folders.get(&key).cloned();
        self.phone = Some(Phone { udid, roll: None });

        match known {
            Some(path) if self.folder.path() == Some(path.as_path()) => None,
            Some(path) => {
                self.folder = Folder::Opening(path.clone());
                Some(path)
            }
            None if self.folders.is_empty() => None,
            None => {
                if let Some(path) = self.folder.path() {
                    self.folder = Folder::Unset {
                        suggested: Some(path.to_path_buf()),
                    }
                }
                None
            }
        }
    }

    /// With no phone, take a ready one, the report's phone first, but never
    /// during a copy: a copy that is winding down after its phone left still
    /// holds the only handle that can stop it. Answers the folder to read.
    fn take_ready(&mut self) -> Option<PathBuf> {
        if self.phone.is_some() || self.copying() {
            return None;
        }

        let Devices::Listed(devices) = &self.devices else {
            return None;
        };

        let reported = match &self.run {
            Some(Run::Finished(report)) => Some(report.udid.as_str()),
            _ => None,
        };
        let mut ready = devices
            .iter()
            .filter(|device| matches!(device, Device::Ready { .. }));
        let udid = match ready.clone().find(|device| Some(device.udid()) == reported) {
            Some(device) => device,
            // A report that left some waits for its phone: another phone
            // would put it away unseen, so that one waits to be chosen.
            None if self.awaited().is_some() => return None,
            None => ready.next()?,
        }
        .udid()
        .to_string();

        // A report of another phone is over: its count and its Continue
        // would be about this one.
        if reported.is_some_and(|reported| reported != udid) {
            self.run = None
        }

        self.take(udid)
    }

    /// Read the camera roll again, after a failure or a photo taken since,
    /// and the folder, which another tool may have imported into. Answers the
    /// reading to start and the folder to read.
    pub fn rescan(&mut self) -> Next {
        if !self.act() {
            return Next::default();
        }

        if let Some(phone) = &mut self.phone {
            phone.roll = None
        }

        let known = match &self.folder {
            Folder::Known { path, .. } => Some(path.clone()),
            _ => None,
        };
        self.then(known)
    }

    /// The reading to start, if one is due: the phone we are on is ready and
    /// its camera roll is not read or being read.
    pub fn start_reading(&mut self) -> Option<Reading> {
        let udid = self.phone.as_ref()?.udid.clone();

        if !matches!(self.listed(&udid), Some(Device::Ready { .. })) {
            return None;
        }

        if self.phone.as_ref()?.roll.is_some() {
            return None;
        }

        let ticket = self.ticket();
        self.phone.as_mut()?.roll = Some(Roll::Reading {
            ticket,
            phase: Phase::Counting,
            seen: 0,
            announced: Vec::new(),
            failed: None,
        });

        Some((udid, ticket))
    }

    /// Until Photos is read, the photo just found could be hidden or
    /// outside the requested favorites.
    fn shows_while_reading(&self) -> bool {
        self.takes().hidden() && !self.favorites_only
    }

    /// The count so far, or the full count while the walk checks the rest.
    /// Answers whether the walk should go on.
    pub fn roll_seen(
        &mut self,
        ticket: u64,
        count: usize,
        latest: Option<String>,
        phase: Phase,
    ) -> bool {
        let show_latest = self.shows_while_reading();
        let Some(Roll::Reading {
            phase: current,
            seen,
            announced,
            failed,
            ..
        }) = self.reading(ticket)
        else {
            return false;
        };

        *current = phase;
        *seen = count;
        *failed = None;

        let latest = latest.filter(|_| show_latest);

        // A hundred files with no new photo still name the same one again.
        if let Some(path) = latest
            && announced.last() != Some(&path)
        {
            announced.push(path)
        }

        true
    }

    /// A walk ended, with the camera roll, why it is undated if it is, and
    /// what it missed.
    /// Answers whether to try again.
    pub fn roll_read(&mut self, ticket: u64, result: Result<Walked, Need>) -> bool {
        let Some(roll) = self.reading(ticket) else {
            return false;
        };

        match result {
            Ok(walked) => {
                *roll = Roll::Done(walked);

                // The window is about the next run now, unless the report is
                // of this phone and left some: then its Continue is that run.
                // Never the copy that is running: dropping it drops the only
                // handle that can stop it.
                if !self.copying() && !self.resumable() {
                    self.run = None
                }

                false
            }
            Err(reason) => {
                if let Roll::Reading { failed, .. } = roll {
                    *failed = Some(reason)
                }

                true
            }
        }
    }

    /// The report is of the phone we are on, and that run did not do all of it.
    fn resumable(&self) -> bool {
        self.awaited().is_some_and(|udid| self.on(udid))
    }

    /// The phone of a report whose run did not do all of it: its Continue
    /// is the next run, once that phone is read again. Not while the folder
    /// cannot be used: then the window shows the folder step, not the report.
    fn awaited(&self) -> Option<&str> {
        if !matches!(self.folder, Folder::Known { .. }) {
            return None;
        }

        match &self.run {
            Some(Run::Finished(report))
                if !matches!(report.end, End::Done) || report.trouble.is_some() =>
            {
                Some(&report.udid)
            }
            _ => None,
        }
    }

    /// The window may be shown this file of the phone we are on: a photo the
    /// walk has announced, or once it has ended, a file it found. Never one
    /// the view keeps back: a Hidden-album photo the folder leaves on the
    /// iPhone, or while Photos is unread, any photo of such a folder. The
    /// window asks for prints of what it was told about, never for whatever
    /// it names.
    pub fn shows(&self, udid: &str, path: &str) -> bool {
        let Some(phone) = self.phone.as_ref().filter(|phone| phone.udid == udid) else {
            return false;
        };
        match &phone.roll {
            Some(Roll::Reading { announced, .. }) => {
                self.shows_while_reading() && announced.iter().any(|file| file == path)
            }
            Some(Roll::Done(walked)) => {
                let hidden = self.takes().hidden();
                (hidden || walked.undated.is_none())
                    && walked
                        .selected(self.favorites_only)
                        .any(|file| file.path == path && (hidden || !file.hidden))
            }
            None => false,
        }
    }

    /// The reading with this ticket is still the one waited for.
    pub fn reads(&self, ticket: u64) -> bool {
        self.phone
            .as_ref()
            .and_then(|phone| phone.roll.as_ref())
            .is_some_and(|roll| matches!(roll, Roll::Reading { ticket: t, .. } if *t == ticket))
    }

    /// The roll, while it is being read with this ticket.
    fn reading(&mut self, ticket: u64) -> Option<&mut Roll> {
        self.phone
            .as_mut()?
            .roll
            .as_mut()
            .filter(|roll| matches!(roll, Roll::Reading { ticket: t, .. } if *t == ticket))
    }

    fn listed(&self, udid: &str) -> Option<&Device> {
        match &self.devices {
            Devices::Listed(devices) => devices.iter().find(|device| device.udid() == udid),
            Devices::Unavailable { .. } => None,
        }
    }

    fn on(&self, udid: &str) -> bool {
        self.phone.as_ref().is_some_and(|phone| phone.udid == udid)
    }

    /// The device the window is about: our phone, or else the first listed.
    /// With no phone, a copy winding down and a report waiting for its phone
    /// are about that phone, and show no other.
    fn chosen(&self) -> Option<&Device> {
        if let Some(phone) = &self.phone {
            return self.listed(&phone.udid);
        }

        if self.copying() {
            return None;
        }

        if let Some(udid) = self.awaited() {
            return self.listed(udid);
        }

        match &self.devices {
            Devices::Listed(devices) => devices.first(),
            Devices::Unavailable { .. } => None,
        }
    }

    /// A copy runs, or an update installs: the person can only press Stop.
    fn busy(&self) -> bool {
        // An update that is installing restarts the app, which would end it.
        self.copying()
            || matches!(
                &self.update,
                Some(Newer {
                    stage: Stage::Installing,
                    ..
                })
            )
    }

    /// Every action of the person except Stop. Refused while busy: a copy
    /// owns the phone, the folder and the settings it started with, and its
    /// cancel handle is the only way to stop it. Otherwise a finished report is
    /// put away: the question has changed.
    fn act(&mut self) -> bool {
        if self.busy() {
            return false;
        }

        self.run = None;
        true
    }

    /// Start a copy of what is new. Answers what the copy needs: the phone,
    /// the folder with its settings, and the list the button promised.
    pub fn start_import(&mut self) -> Option<Import> {
        // Not `act`: a refused import keeps the report that says why.
        if self.busy() {
            return None;
        }

        let (
            Some(Device::Ready {
                udid,
                version,
                name,
            }),
            Some(Roll::Done(walked)),
            Folder::Known { path, facts },
        ) = (
            self.phone
                .as_ref()
                .and_then(|phone| self.listed(&phone.udid)),
            self.roll(),
            &self.folder,
        )
        else {
            return None;
        };

        // Without Photos' record, a folder that leaves hidden photos on
        // the iPhone would get them with the rest.
        if walked.undated.is_some() && !facts.settings.takes.hidden() {
            return None;
        }

        let mut media: Vec<Media> = wanted(
            walked.selected(self.favorites_only),
            facts.settings.takes,
            self.range,
            &facts.keys,
        )
        .cloned()
        .collect();
        // The phone lists a folder in no useful order, so a Live Photo's
        // clip can come long after its still. Each photo's files go
        // together: the count rises as photos finish, and a stop leaves no
        // still without its clip.
        media.sort_by_cached_key(Media::owner);

        if media.is_empty() {
            return None;
        }

        let import = Import {
            udid: udid.clone(),
            path: path.clone(),
            settings: facts.settings.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
            media,
            about: about(version, walked.undated.as_deref()),
        };
        let name = name.clone();

        // The phone imports into this folder from now on.
        self.folders
            .insert(phone_key(&import.udid), import.path.clone());

        // No update work while a copy runs: its install would end the copy.
        self.cancel_update();
        self.folder_ticket = None;

        self.run = Some(Run::Copying {
            progress: Progress {
                done: 0,
                total: items(&import.media),
                bytes: 0,
                total_bytes: import.media.iter().map(|file| file.size).sum(),
                eta: None,
                latest: None,
            },
            cancel: import.cancel.clone(),
            name,
        });

        Some(import)
    }

    /// How far the running copy has got. Nothing else changes: the copy's
    /// progress is sent as the last view with this run in it.
    pub fn progress(&mut self, now: Progress) {
        if let Some(Run::Copying { progress, .. }) = &mut self.run {
            *progress = now
        }
    }

    /// The copy ended, in any way, and the folder was read after it. The
    /// report always lands. Answers the reading to start: a phone that became
    /// ready during the copy waited for it.
    /// `about` is the phone and the app, for the report's details: they are
    /// written once it is known how the run ended.
    pub fn copied(
        &mut self,
        report: Report,
        about: &str,
        path: &Path,
        read: Result<FolderFacts, String>,
    ) -> Next {
        // Only a phone that left clears `phone` during a copy. The files it
        // was on failed because it left; Continue fetches them once it is back.
        let unplugged = self.phone.is_none()
            && match report.end {
                End::Stopped => true,
                End::Done => report.trouble.is_some(),
                _ => false,
            };
        let name = match &self.run {
            Some(Run::Copying { name, .. }) => name.clone(),
            _ => String::new(),
        };
        let report = if unplugged {
            Report {
                end: End::Unplugged,
                trouble: None,
                name,
                ..report
            }
        } else {
            Report { name, ..report }
        }
        .described(about);

        // A file that could not be copied may be gone from the phone, or
        // changed: the roll is read again, so Continue offers what is there.
        if report.trouble.is_some()
            && let Some(phone) = &mut self.phone
        {
            phone.roll = None
        }

        self.run = Some(Run::Finished(report));
        self.land_folder(path, read);
        self.then(None)
    }

    /// The phone would not open its files when the import began: nothing
    /// ran. Its camera roll is read again, so the window says what the phone
    /// needs, as it does before an import.
    pub fn refused(&mut self) -> Next {
        self.run = None;
        if let Some(phone) = &mut self.phone {
            phone.roll = None
        }
        self.then(None)
    }

    /// A read of a folder ended: the one being opened, or the one we are on,
    /// read again after a copy or Check again. An answer about a folder we have
    /// left says nothing about the one we are on. A folder that has taken
    /// nothing holds the person's settings only in memory, which its read
    /// does not know, so they stay, also after an import that failed before
    /// its first file. Once it has taken files, rollport-library.db holds them,
    /// and the read wins: another window may have changed them.
    fn land_folder(&mut self, path: &Path, read: Result<FolderFacts, String>) {
        let unsaved = match &self.folder {
            Folder::Opening(on) if on == path => None,
            Folder::Known { path: on, facts } if on == path => Some(facts.settings.clone()),
            _ => return,
        };
        let path = path.to_path_buf();

        self.folder = match read {
            Ok(facts) => Folder::Known {
                path,
                facts: FolderFacts {
                    settings: match unsaved {
                        Some(settings) if facts.keys.is_empty() => settings,
                        _ => facts.settings.clone(),
                    },
                    ..facts
                },
            },
            Err(reason) => Folder::Broken { path, reason },
        }
    }

    /// Tell a running copy to stop after the chunk it is on.
    pub fn stop(&self) {
        if let Some(Run::Copying { cancel, .. }) = &self.run {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed)
        }
    }

    pub fn copying(&self) -> bool {
        matches!(self.run, Some(Run::Copying { .. }))
    }

    /// What the folder in use takes; without one, what a new folder would.
    fn takes(&self) -> Takes {
        self.folder
            .facts()
            .map_or(Takes::EVERYTHING, |facts| facts.settings.takes)
    }

    /// The roll of the phone we are on.
    fn roll(&self) -> Option<&Roll> {
        self.phone.as_ref()?.roll.as_ref()
    }

    pub fn view(&self) -> Flow {
        // Read once a view, so every count agrees on what today is.
        let today = chrono::Local::now().date_naive();
        let (roll, fresh) = match self.roll() {
            None => (None, None),
            Some(Roll::Reading {
                phase,
                seen,
                announced,
                failed,
                ..
            }) => (
                Some(RollView::Reading {
                    phase: *phase,
                    seen: *seen,
                    // The selection can change after the photo was announced.
                    latest: announced
                        .last()
                        .filter(|_| self.shows_while_reading())
                        .cloned(),
                    failed: failed.clone(),
                }),
                None,
            ),
            Some(Roll::Done(walked)) => {
                let fresh = self.fresh(walked);
                let view = self.done_view(walked, &fresh, today);
                (Some(view), Some(fresh))
            }
        };
        let takes = self.takes();

        Flow {
            source: self.source(),
            folder: self.folder_view(),
            roll,
            run: self.run.clone(),
            range: self.range,
            favorites_only: self.favorites_only,
            presets: PRESETS
                .map(|range| Preset {
                    range,
                    items: fresh.as_deref().map(|fresh| {
                        items(
                            fresh
                                .iter()
                                .copied()
                                .filter(|file| fits(file, takes, range, today)),
                        )
                    }),
                })
                .into(),
            updates: self.updates(),
        }
    }

    /// The files of the roll the folder has never taken, whatever it takes:
    /// the folder's keys asked once a file, not once for every count.
    fn fresh<'a>(&self, walked: &'a Walked) -> Vec<&'a Media> {
        let media = walked.selected(self.favorites_only);
        match self.folder.facts() {
            Some(facts) if !facts.keys.is_empty() => media
                .filter(|file| !facts.keys.contains(&key(file)))
                .collect(),
            // Without a folder, everything the phone has is new.
            _ => media.collect(),
        }
    }

    fn source(&self) -> Source {
        match &self.devices {
            Devices::Unavailable { reason } => Source::Unavailable {
                reason: reason.clone(),
            },
            Devices::Listed(devices) if devices.is_empty() => Source::Missing,
            Devices::Listed(devices) => Source::Listed {
                devices: devices.clone(),
                chosen: self.chosen().cloned(),
            },
        }
    }

    /// A roll that is read, as the window is shown it. `fresh` is what the
    /// folder has never taken of it.
    fn done_view(&self, walked: &Walked, fresh: &[&Media], today: chrono::NaiveDate) -> RollView {
        let (takes, range) = (self.takes(), self.range);
        let undated = walked.undated.is_some();
        let inside = |file: &&Media, takes: Takes| fits(file, takes, range, today);

        // Without Photos' record any photo could be a hidden one, so a folder
        // that leaves those on the iPhone shows none.
        let unsure = undated && !takes.hidden();
        let shown = |mut batch: Batch| {
            if unsure {
                batch.newest.clear();
            }
            batch
        };

        RollView::Done {
            all: shown(Batch::of(
                walked
                    .selected(self.favorites_only)
                    .filter(|file| inside(file, takes)),
            )),
            new: shown(Batch::of(
                fresh.iter().copied().filter(|file| inside(file, takes)),
            )),
            undated,
            favorites_available: walked.favorites_available,
            missed: walked.missed,
            counts: counts(
                fresh
                    .iter()
                    .copied()
                    .filter(|file| inside(file, Takes::EVERYTHING.with_hidden(takes.hidden()))),
            ),
            hidden: items(
                fresh
                    .iter()
                    .copied()
                    .filter(|file| file.hidden && inside(file, takes.with_hidden(true))),
            ),
        }
    }

    fn folder_view(&self) -> FolderView {
        match &self.folder {
            Folder::Unset { suggested } => FolderView::Unset {
                suggested: suggested.as_deref().map(shorten),
            },
            Folder::Opening(path) => FolderView::Opening {
                path: shorten(path),
            },
            Folder::Broken { path, reason } => FolderView::Broken {
                path: shorten(path),
                reason: reason.clone(),
            },
            Folder::Known { path, facts } => FolderView::Known {
                path: shorten(path),
                frozen: !facts.keys.is_empty(),
                last_import: facts.last,
                free: facts.free,
                network: facts.network,
                layout: facts.settings.layout.clone(),
                example: render(&facts.settings.layout, "IMG_0001.HEIC", specimen()),
                takes: facts.settings.takes,
            },
        }
    }

    /// The last view sent, brought up to date after a change to the run
    /// alone: the copy's progress.
    pub fn patch_run(&self, view: &mut Flow) {
        view.run = self.run.clone();
    }

    /// The same after a change to the update alone: a download's percent.
    pub fn patch_updates(&self, view: &mut Flow) {
        view.updates = self.updates();
    }

    pub fn updates(&self) -> Updates {
        Updates {
            check: self.check_updates,
            // Hidden during a copy, which an install would end. Turned off,
            // an offer hides; an install under way stays.
            newer: self
                .update
                .clone()
                .filter(|_| !self.copying())
                .filter(|newer| {
                    self.check_updates
                        || matches!(newer.stage, Stage::Downloading { .. } | Stage::Installing)
                }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_name_every_file_left_and_why_the_dates_are_the_files() {
        let report = Report {
            imported: 3,
            end: End::Stopped,
            trouble: Some(Trouble(vec![
                ("IMG_0001.HEIC".into(), "timed out".into()),
                ("".into(), "the copy stopped unexpectedly".into()),
            ])),
            ..finished()
        }
        .described(&about("26.0", Some("Photos.sqlite: cannot open it")));

        let details = report.details;
        assert!(details.contains("iPhone with iOS 26.0\n"));
        let lines: Vec<&str> = details.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "Dates: from the files, as Photos could not be read: Photos.sqlite: cannot open it",
                "Ended: stopped",
                "Imported: 3",
                "Not copied: 2",
                "  IMG_0001.HEIC: timed out",
                "  a file: the copy stopped unexpectedly",
            ]
        );
    }

    #[test]
    fn a_batch_tells_kinds_apart_and_names_the_newest_prints() {
        let file = |path: &str, live_video: bool, second| Media {
            hidden: false,
            favorite: false,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            size: 10,
            mtime: chrono::NaiveDateTime::default(),
            taken: chrono::DateTime::from_timestamp(second, 0)
                .unwrap()
                .fixed_offset(),
            kind: if live_video {
                Kind::LiveVideo
            } else {
                Kind::of(path)
            },
        };
        let media = [
            file("/DCIM/100APPLE/IMG_0001.HEIC", false, 1),
            file("/DCIM/100APPLE/IMG_0001.MOV", true, 5),
            file("/DCIM/100APPLE/IMG_0002.MOV", false, 3),
            file("/DCIM/100APPLE/IMG_0003.JPG", false, 4),
            file("/DCIM/100APPLE/IMG_0004.JPG", false, 2),
            file(
                "/PhotoData/Mutations/DCIM/100APPLE/IMG_0003/Adjustments/FullSizeRender.jpg",
                false,
                6,
            ),
            // An edit and a clip whose photos the folder already has.
            file(
                "/PhotoData/Mutations/DCIM/100APPLE/IMG_0005/Adjustments/FullSizeRender.jpg",
                false,
                7,
            ),
            file("/DCIM/100APPLE/IMG_0006.MOV", true, 0),
        ];
        let print = |path: &str, kind, edit| Print {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            kind,
            edit,
        };

        assert_eq!(
            Batch::of(&media),
            Batch {
                files: 8,
                // A photo with its clip and its edit is one; an edit or a
                // clip on its own is one too.
                items: 6,
                bytes: 80,
                kinds: Counts::from([
                    (Kind::Photo, 3),
                    (Kind::LivePhoto, 0),
                    (Kind::LiveVideo, 1),
                    (Kind::Video, 1),
                    (Kind::Screenshot, 0),
                    (Kind::ScreenRecording, 0),
                ]),
                edits: 1,
                // An item is as new as its photo: IMG_0003's newer edit
                // does not make it newer.
                newest: vec![
                    print(
                        "/PhotoData/Mutations/DCIM/100APPLE/IMG_0005/Adjustments/FullSizeRender.jpg",
                        Kind::Photo,
                        true
                    ),
                    print("/DCIM/100APPLE/IMG_0003.JPG", Kind::Photo, false),
                    print("/DCIM/100APPLE/IMG_0002.MOV", Kind::Video, false),
                ],
            }
        );
    }

    /// Live Photo videos taken after their photos: then they are what counts.
    #[test]
    fn a_batch_of_only_clips_counts_the_clips() {
        let clip = |path: &str| Media {
            kind: Kind::LiveVideo,
            ..Media::at(path, "2026-09-02 15:04:11")
        };
        let clips = [
            clip("/DCIM/100APPLE/IMG_0001.MOV"),
            clip("/DCIM/100APPLE/IMG_0002.MOV"),
        ];
        assert_eq!(Batch::of(&clips).items, 2);
    }

    fn when(text: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn seven_days_is_today_and_the_six_before_it() {
        let range = Range::Last { days: 7 };

        // `takes` asks the clock too: a run across midnight is tried again.
        loop {
            let today = chrono::Local::now().date_naive();
            let answers = [
                range.takes(today, today),
                range.takes(today - chrono::Duration::days(6), today),
                range.takes(today - chrono::Duration::days(7), today),
            ];

            if chrono::Local::now().date_naive() == today {
                assert_eq!(answers, [true, true, false]);
                break;
            }
        }
    }

    #[test]
    fn a_layout_names_a_file() {
        let mtime = when("2026-09-02 15:04:11");

        assert_eq!(
            render("{taken:%Y-%m-%d_%H-%M-%S}_{name}", "IMG_0001.HEIC", mtime),
            "2026-09-02_15-04-11_IMG_0001.HEIC"
        );
        // What 0.1.0 wrote into its folders.
        assert_eq!(
            render("{mtime:%Y-%m-%d_%H-%M-%S}_{name}", "IMG_0001.HEIC", mtime),
            "2026-09-02_15-04-11_IMG_0001.HEIC"
        );
        assert_eq!(
            render("{mtime:%Y}/{mtime:%m}/{name}", "IMG_0001.HEIC", mtime),
            "2026/09/IMG_0001.HEIC"
        );
        assert_eq!(render("{name}", "IMG_0001.HEIC", mtime), "IMG_0001.HEIC");
    }

    #[test]
    fn a_layout_we_do_not_understand_does_not_break_the_import() {
        let mtime = when("2026-09-02 15:04:11");

        // An unknown token disappears; a brace with no closer is just text.
        assert_eq!(
            render("{nonsense}_{name}", "IMG_1.MOV", mtime),
            "_IMG_1.MOV"
        );
        assert_eq!(render("{unclosed", "IMG_1.MOV", mtime), "{unclosed");
        assert_eq!(render("", "IMG_1.MOV", mtime), "");
    }

    /// chrono panics on a specifier it cannot parse, and %z and its kin ask a
    /// naive time for an offset it has not got. Either would take the app
    /// down, since render runs under the lock every other thread needs.
    #[test]
    fn a_layout_we_cannot_print_does_not_take_the_app_down() {
        let mtime = when("2026-09-02 15:04:11");

        for bad in ["%Q", "%", "%Y%", "%E", "%z", "%:z", "%#z", "%+"] {
            assert_eq!(render(&format!("{{mtime:{bad}}}"), "IMG_1.HEIC", mtime), "");
            assert_eq!(
                check_layout(&format!("{{mtime:{bad}}}_{{name}}")),
                Err("A {taken:…} in this pattern gives no date. Use codes like %Y, %m and %d.")
            );
        }

        assert_eq!(
            render("{mtime:%Y}-{mtime:%Q}-{name}", "IMG_1.HEIC", mtime),
            "2026--IMG_1.HEIC"
        );
    }

    #[test]
    fn a_folder_only_keeps_a_pattern_that_names_a_file_inside_it() {
        assert_eq!(check_layout(&default_layout()), Ok(()));
        assert_eq!(check_layout("{mtime:%Y}/{mtime:%m}/{name}"), Ok(()));

        // A name every file shares.
        for same in [
            "{nonsense}",
            "{{name}}",
            "",
            "{mtime:%Y}",
            "IMG_0001.HEIC",
            "{taken:IMG_0001.HEIC}",
        ] {
            assert_eq!(
                check_layout(same),
                Err("Add {name}. Without it, every file gets the same name."),
                "{same}"
            );
        }

        // Braces that print nothing.
        for unknown in ["{mtime}_{name}", "{nonsense}_{name}", "{name:upper}_{name}"] {
            assert_eq!(
                check_layout(unknown),
                Err("Only {name} and {taken:…} work between braces."),
                "{unknown}"
            );
        }

        // A folder's name longer than a disk holds.
        assert_eq!(
            check_layout(&format!("{}/{{name}}", "a".repeat(300))),
            Err("This pattern makes names too long for a disk. Use a shorter one.")
        );

        // Out of the folder, or no file at all.
        for outside in ["/Users/me/{name}", "../{name}", "{mtime:%Y}/{name}/"] {
            assert_eq!(
                check_layout(outside),
                Err("The pattern must name a file inside this folder."),
                "{outside}"
            );
        }
    }

    /// A folder moves between machines with its layout, so a name Windows
    /// cannot hold is refused on a Mac too.
    #[test]
    fn a_folder_only_keeps_a_pattern_windows_can_hold() {
        for windows in [
            "{mtime:%H:%M}_{name}",
            "{mtime:%Y}\\{name}",
            "CON/{name}",
            "nul.txt/{name}",
            "{mtime:%Y}./{name}",
            "{mtime:%Y} /{name}",
            "why?_{name}",
        ] {
            assert_eq!(
                check_layout(windows),
                Err(
                    "This name would not work on Windows. Leave out < > : \" | ? * \\ and names like CON."
                ),
                "{windows}"
            );
        }

        assert_eq!(check_layout("CONTACTS/{name}"), Ok(()));
        assert_eq!(check_layout("{mtime:%Y-%m-%d %H.%M}_{name}"), Ok(()));
    }

    #[test]
    fn a_folder_can_leave_one_half_of_the_camera_roll_behind() {
        let mut state = state(vec![phone("a")]);

        open(&mut state, folder(HashSet::new()));

        let file = |path: &str, live_video: bool| {
            let file = Media::at(path, "2026-09-02 15:04:11");
            Media {
                kind: if live_video {
                    Kind::LiveVideo
                } else {
                    file.kind
                },
                ..file
            }
        };

        // A Live Photo (its still and its clip), a film, and a photo.
        read(
            &mut state,
            vec![
                file("/DCIM/100APPLE/IMG_0001.HEIC", false),
                file("/DCIM/100APPLE/IMG_0001.MOV", true),
                file("/DCIM/100APPLE/IMG_0002.MOV", false),
                file("/DCIM/100APPLE/IMG_0003.HEIC", false),
            ],
        );

        for (takes, files) in [
            (Takes::EVERYTHING, 4),
            (Takes::read_0_1_0("noLiveVideos"), 3),
            (Takes::read_0_1_0("photos"), 2),
            (Takes::read_0_1_0("videos"), 1),
        ] {
            change_setting(&mut state, Setting::Takes(takes)).unwrap();
            assert_eq!(fresh(&state).files, files);
        }
        assert!(fresh(&state).newest[0].path.ends_with("IMG_0002.MOV"));
    }

    /// A folder that skipped Live Photo videos was answering this question
    /// before it had a name.
    #[test]
    fn a_folder_that_has_never_said_takes_everything() {
        assert_eq!(Takes::read(""), Takes::EVERYTHING);
        assert_eq!(Takes::read("nonsense"), Takes::EVERYTHING);
        assert_eq!(Takes::read_0_1_0(""), Takes::EVERYTHING);
        // A list under `takes`, as the first build of 0.2.0 wrote it.
        assert_eq!(
            Takes::read_0_1_0("photos,livePhotos"),
            Takes::read("photos,livePhotos")
        );
        // What 0.1.0 wrote takes what it took then.
        assert_eq!(
            Takes::read_0_1_0("noLiveVideos").stored(),
            "photos,livePhotos,videos,screenshots,screenRecordings"
        );
        assert_eq!(
            Takes::read_0_1_0("photos").stored(),
            "photos,livePhotos,screenshots"
        );
        assert_eq!(
            Takes::read_0_1_0("videos").stored(),
            "videos,screenRecordings"
        );
        // And every answer this version writes reads back the same, in the
        // folder and from the window.
        for bits in 0..=Takes::EVERYTHING.0 {
            let some = Takes(bits);
            if some.any() {
                assert_eq!(Takes::read(&some.stored()), some);
                let sent = serde_json::to_string(&some).unwrap();
                assert_eq!(serde_json::from_str::<Takes>(&sent).unwrap(), some);
            }
        }
        assert_eq!(Takes::read("photos").stored(), "photos");
    }

    /// Two days typed as a range are both in it.
    /// It is worked out under the lock: a panic there takes the app with it.
    #[test]
    fn the_longest_range_reaches_back_without_overflowing() {
        assert!(
            Range::Last { days: u32::MAX }.takes(chrono::NaiveDate::MIN, chrono::NaiveDate::MAX)
        );
    }

    #[test]
    fn a_range_between_two_days_takes_both() {
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 9, d).unwrap();
        let range = Range::Between {
            from: day(4),
            to: day(11),
        };

        assert!(range.takes(day(4), day(1)));
        assert!(range.takes(day(11), day(1)));
        assert!(!range.takes(day(3), day(1)));
        assert!(!range.takes(day(12), day(1)));

        let mut state = state(vec![phone("a")]);
        state.set_range(Range::Between {
            from: day(11),
            to: day(4),
        });
        assert!(
            matches!(state.range, Range::Between { from, to } if from == day(4) && to == day(11))
        );
    }

    /// A range belongs to one run: another phone starts at Any date, and the
    /// Continue of a run that left some goes on with it.
    #[test]
    fn a_range_stays_with_its_run() {
        // The days of the photo `start` copies.
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 9, d).unwrap();
        let week = Range::Between {
            from: day(1),
            to: day(7),
        };

        let mut switched = state(vec![phone("a"), phone("b")]);
        open(&mut switched, folder(HashSet::new()));
        switched.set_range(week);
        switched.choose_device("b".into());
        assert!(switched.range == Range::Everything);

        let mut replugged = state(vec![phone("a")]);
        replugged.set_range(week);
        pulled(&mut replugged, End::Stopped);
        replugged.heard(listed(vec![phone("a")]));
        assert_eq!(on(&replugged), Some("a"));
        assert!(replugged.range == week);
    }

    /// Only favorites lasts until quit, even when chosen before connecting.
    #[test]
    fn favorites_stay_selected_across_phones_and_folders() {
        let mut session = state(vec![]);
        open(&mut session, folder(HashSet::new()));
        session.set_favorites_only(true);
        session.heard(listed(vec![phone("a")]));
        assert!(session.view().favorites_only);
        session.heard(listed(vec![]));
        session.heard(listed(vec![phone("a"), phone("b")]));
        assert_eq!(on(&session), Some("a"));
        assert!(session.view().favorites_only);

        session.choose_device("b".into());
        assert_eq!(on(&session), Some("b"));
        assert!(session.view().favorites_only);
        session.choose_destination("/tmp/y".into());
        session.land_folder(Path::new("/tmp/y"), Ok(folder(HashSet::new())));
        assert!(session.view().favorites_only);
        assert!(!state(vec![phone("b")]).view().favorites_only);
    }

    /// The same favorites should lead the previews, counts and import. A
    /// change of heart about a file does not change its import history.
    #[test]
    fn favorites_narrow_every_count_and_the_copy_together() {
        let mut state = state(vec![phone("a")]);
        let mut already = media("/DCIM/1/old.JPG", 12);
        let day = already.taken.date_naive();
        open(&mut state, folder(HashSet::from([key(&already)])));
        already.favorite = true;
        let favorite = |path| Media {
            favorite: true,
            ..Media::at(path, "2026-09-02 15:04:11")
        };
        let mut hidden = favorite("/DCIM/1/hidden.JPG");
        hidden.hidden = true;
        read(
            &mut state,
            vec![
                already,
                media("/DCIM/1/plain.JPG", 10),
                favorite("/DCIM/1/picked.JPG"),
                favorite("/DCIM/1/film.MOV"),
                hidden,
                Media {
                    favorite: true,
                    ..Media::at("/DCIM/1/earlier.JPG", "2001-01-01 12:00:00")
                },
            ],
        );
        state.set_range(Range::Between { from: day, to: day });
        change_setting(&mut state, Setting::Takes(Takes::read("photos"))).unwrap();
        assert_eq!(fresh(&state).items, 2);
        state.set_favorites_only(true);
        let view = state.view();
        assert!(view.favorites_only);
        assert_eq!(view.presets[0].items, Some(2));
        let Some(RollView::Done {
            all,
            new,
            counts,
            hidden,
            ..
        }) = view.roll
        else {
            panic!("the camera roll should be read");
        };
        assert_eq!((all.items, new.items, new.bytes), (2, 1, 1));
        assert_eq!(
            (counts[&Kind::Photo], counts[&Kind::Video], hidden),
            (1, 1, 1)
        );
        assert_eq!(new.newest[0].path, "/DCIM/1/picked.JPG");
        assert!(state.shows("a", "/DCIM/1/picked.JPG"));
        assert!(!state.shows("a", "/DCIM/1/plain.JPG"));
        assert!(!state.shows("a", "/DCIM/1/hidden.JPG"));
        let import = state.start_import().expect("the copy should start");
        assert_eq!(import.media.len(), 1);
        assert_eq!(import.media[0].path, new.newest[0].path);
    }

    /// A retry never broadens the selection. Only a new scan with readable
    /// marks can resume a favorites import after the cable came out.
    #[test]
    fn favorites_stay_selected_on_reconnect_and_check_again() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, takes_hidden());
        let files = vec![
            Media {
                favorite: true,
                ..media("/DCIM/1/A.JPG", 1)
            },
            media("/DCIM/1/B.JPG", 1),
        ];
        assert!(!state.favorites_only);
        read(&mut state, files.clone());
        state.set_favorites_only(true);
        assert!(state.start_import().is_some());
        state.heard(listed(vec![]));
        state.copied(
            Report::ended("a", End::Stopped),
            "",
            Path::new("/tmp/x"),
            Ok(takes_hidden()),
        );
        state.heard(listed(vec![phone("a")]));
        assert!(state.favorites_only);
        let at = ticket(&state);
        state.roll_seen(at, 100, Some(files[1].path.clone()), Phase::Counting);
        assert!(!state.shows("a", &files[1].path));
        assert!(matches!(
            state.view().roll,
            Some(RollView::Reading { latest: None, .. })
        ));
        state.roll_read(at, Ok(unread_photos(files.clone())));
        assert!(state.start_import().is_none());
        assert!(reported(&state));
        state.rescan();
        read(&mut state, files);
        let import = state.start_import().expect("favorites are known again");
        assert_eq!(import.media.len(), 1);
        assert_eq!(import.media[0].path, "/DCIM/1/A.JPG");
    }

    /// Some Photos databases supply dates and hidden flags without favorite
    /// marks. A partial set of marks is never enough to offer a copy.
    #[test]
    fn unavailable_favorites_block_only_a_favorites_import() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        let file = Media {
            favorite: true,
            ..media("/DCIM/1/A.JPG", 1)
        };
        state.set_favorites_only(true);
        state.roll_read(
            ticket(&state),
            Ok(Walked {
                favorites_available: false,
                ..walked(vec![file])
            }),
        );
        assert!(matches!(
            state.view().roll,
            Some(RollView::Done {
                favorites_available: false,
                undated: false,
                ..
            })
        ));
        assert_eq!(fresh(&state).items, 0);
        assert!(!state.shows("a", "/DCIM/1/A.JPG"));
        assert!(state.start_import().is_none());
        state.set_favorites_only(false);
        assert_eq!(fresh(&state).items, 1);
        assert!(state.start_import().is_some());
    }

    /// A run that ended changed what is new. What was new before it would
    /// offer to import what was just imported.
    #[test]
    fn a_run_that_ended_counts_again() {
        let one = media("/DCIM/100APPLE/IMG_0001.HEIC", 1);
        let two = media("/DCIM/100APPLE/IMG_0002.HEIC", 1);

        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(&mut state, vec![one.clone(), two.clone()]);
        assert!(state.start_import().is_some());

        state.copied(
            finished(),
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::from([key(&one), key(&two)]))),
        );
        assert_eq!(fresh(&state).files, 0);
    }

    /// A folder not yet imported into holds its settings only in memory. The
    /// read says what rollport-library.db holds; the settings are the person's.
    #[test]
    fn checking_again_keeps_the_settings_the_person_set() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        change_setting(&mut state, Setting::Takes(Takes::read_0_1_0("photos"))).unwrap();

        state.rescan();
        state.land_folder(Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        assert!(matches!(
            state.view().folder,
            FolderView::Known { takes, .. } if takes == Takes::read_0_1_0("photos")
        ));
    }

    /// A first import that failed before its first file, as when another
    /// import held the folder, wrote no settings. A retry names the files
    /// as the person chose.
    #[test]
    fn a_first_import_that_failed_keeps_the_settings_the_person_set() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        change_setting(&mut state, Setting::Layout("{name}".into())).unwrap();
        read(&mut state, vec![media("/DCIM/a.JPG", 1)]);
        assert!(state.start_import().is_some());

        state.copied(
            Report::ended("a", End::Busy),
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::new())),
        );
        assert_eq!(state.folder.facts().unwrap().settings.layout, "{name}");
    }

    /// Once a folder has taken files, its rollport-library.db holds the
    /// settings, and another window may have changed them: its read wins.
    #[test]
    fn a_folder_that_has_taken_files_says_what_it_takes() {
        let taken = HashSet::from([key(&media("/DCIM/a.JPG", 1))]);
        let mut state = state(vec![phone("a")]);
        open(&mut state, takes_hidden());
        change_setting(
            &mut state,
            Setting::Takes(Takes::EVERYTHING.with_hidden(true)),
        )
        .unwrap();

        state.rescan();
        state.land_folder(Path::new("/tmp/x"), Ok(folder(taken)));
        read(&mut state, roll_with_a_hidden_photo());

        let import = state.start_import().expect("the copy should start");
        let paths: Vec<&str> = import.media.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["/DCIM/100APPLE/IMG_0001.HEIC"]);
    }

    #[test]
    fn an_import_copies_each_photos_files_together() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(
            &mut state,
            vec![
                media("/DCIM/100APPLE/IMG_0002.HEIC", 1),
                media("/DCIM/100APPLE/IMG_0001.MOV", 1),
                media("/DCIM/100APPLE/IMG_0002.MOV", 1),
                media("/DCIM/100APPLE/IMG_0001.HEIC", 1),
            ],
        );

        let import = state.start_import().expect("the copy should start");
        let paths: Vec<&str> = import.media.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/DCIM/100APPLE/IMG_0001.MOV",
                "/DCIM/100APPLE/IMG_0001.HEIC",
                "/DCIM/100APPLE/IMG_0002.HEIC",
                "/DCIM/100APPLE/IMG_0002.MOV",
            ]
        );
    }

    #[test]
    fn only_the_newest_folder_read_for_a_path_can_land() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        let earlier = state.rescan().folder.unwrap();
        let later = state.rescan().folder.unwrap();
        let already = key(&media("/DCIM/a.JPG", 1));
        state.folder_read(later, Ok(folder(HashSet::from([already.clone()]))));
        state.folder_read(earlier, Ok(folder(HashSet::new())));
        assert!(state.folder.facts().unwrap().keys.contains(&already));
    }

    #[test]
    fn a_copy_retires_the_folder_read_that_started_before_it() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        let earlier = state.rescan().folder.unwrap();
        read(&mut state, vec![media("/DCIM/a.JPG", 1)]);
        assert!(state.start_import().is_some());
        state.folder_read(earlier, Err("older read failed".into()));
        assert!(state.folder.facts().is_some());

        let mut refreshed = folder(HashSet::from([key(&media("/DCIM/a.JPG", 1))]));
        refreshed.settings.layout = "{name}".into();
        state.copied(finished(), "", Path::new("/tmp/x"), Ok(refreshed));
        assert_eq!(state.folder.facts().unwrap().settings.layout, "{name}");
    }

    /// A report waiting for its phone asks for it by name, and the phone
    /// has left by then: the name comes from when the copy started.
    #[test]
    fn a_report_names_the_phone_it_copied_from_after_it_left() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(&mut state, vec![media("/DCIM/a.JPG", 1)]);
        assert!(state.start_import().is_some());
        state.heard(Devices::Listed(Vec::new()));

        let stopped = Report {
            end: End::Stopped,
            ..finished()
        };
        state.copied(stopped, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        let Some(Run::Finished(report)) = &state.run else {
            panic!("the report should land");
        };
        assert!(matches!(report.end, End::Unplugged));
        assert_eq!(report.name, "iPhone");
    }

    #[test]
    fn an_import_refused_for_unknown_hidden_photos_keeps_the_report() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        state.roll_read(
            ticket(&state),
            Ok(unread_photos(vec![media("/DCIM/a.JPG", 1)])),
        );
        state.run = Some(Run::Finished(finished()));

        assert!(state.start_import().is_none());
        assert!(reported(&state));
    }

    fn phone(udid: &str) -> Device {
        Device::Ready {
            udid: udid.into(),
            name: "iPhone".into(),
            version: "26.1".into(),
        }
    }

    fn waiting(udid: &str, need: Need) -> Device {
        Device::Waiting {
            udid: udid.into(),
            need,
        }
    }

    /// These devices listed, as the watcher lands them.
    fn state(devices: Vec<Device>) -> State {
        let mut state = State::new(None, None, HashMap::new(), true);
        state.heard(Devices::Listed(devices));
        state
    }

    fn listed(devices: Vec<Device>) -> Devices {
        Devices::Listed(devices)
    }

    /// The ticket of the reading that is waited for.
    fn ticket(state: &State) -> u64 {
        match state.phone.as_ref().and_then(|phone| phone.roll.as_ref()) {
            Some(Roll::Reading { ticket, .. }) => *ticket,
            _ => panic!("no reading is waited for"),
        }
    }

    /// Photos could be read and supplied favorite marks.
    fn walked(media: Vec<Media>) -> Walked {
        Walked {
            media,
            undated: None,
            missed: 0,
            favorites_available: true,
        }
    }

    /// A walk that found files but could not read Photos knows no favorites.
    fn unread_photos(media: Vec<Media>) -> Walked {
        Walked {
            undated: Some("Photos.sqlite is missing".into()),
            favorites_available: false,
            ..walked(media)
        }
    }

    /// The reading that is waited for lands with this camera roll.
    fn read(state: &mut State, media: Vec<Media>) {
        let ticket = ticket(state);
        state.roll_read(ticket, Ok(walked(media)));
    }

    fn on(state: &State) -> Option<&str> {
        state.phone.as_ref().map(|phone| phone.udid.as_str())
    }

    /// A copy of one new file into /tmp/x, from the phone we are on.
    fn start(state: &mut State) -> Arc<AtomicBool> {
        open(state, folder(HashSet::new()));
        read(state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);
        state.start_import().expect("the copy should start").cancel
    }

    fn finished() -> Report {
        Report {
            imported: 12,
            bytes: 1,
            seconds: 1,
            end: End::Done,
            trouble: None,
            newest: Vec::new(),
            udid: "a".into(),
            name: String::new(),
            details: String::new(),
        }
    }

    /// Options lists its ranges before the roll is read, and counts each once
    /// it is.
    #[test]
    fn each_preset_is_counted_once_the_roll_is_read() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        let items = |state: &State| -> Vec<Option<usize>> {
            state
                .view()
                .presets
                .iter()
                .map(|preset| preset.items)
                .collect()
        };
        assert_eq!(items(&state), [None; 4]);

        // Taken today, 20 days ago and 200 days ago, and one three years ago.
        let ago = |days: i64| {
            let day = chrono::Local::now().naive_local() - chrono::Duration::days(days);
            day.format("%Y-%m-%d %H:%M:%S").to_string()
        };
        read(
            &mut state,
            [0, 20, 200, 1100]
                .iter()
                .map(|days| Media::at(&format!("/DCIM/100APPLE/IMG_{days}.HEIC"), &ago(*days)))
                .collect(),
        );
        assert_eq!(items(&state), [Some(4), Some(1), Some(2), Some(3)]);
    }

    /// What the window is told is new.
    fn fresh(state: &State) -> Batch {
        match state.view().roll {
            Some(RollView::Done { new, .. }) => new,
            _ => panic!("the camera roll has not been read"),
        }
    }

    fn stopped(cancel: &AtomicBool) -> bool {
        cancel.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[test]
    fn a_locked_phone_is_not_preferred_over_a_ready_one() {
        let state = state(vec![waiting("locked", Need::Unlock), phone("ready")]);

        assert_eq!(on(&state), Some("ready"));
    }

    #[test]
    fn unplugging_the_chosen_phone_falls_back_to_what_is_left() {
        let mut state = state(vec![phone("a"), phone("b")]);
        assert!(state.choose_device("b".into()).reading.is_some());
        assert_eq!(on(&state), Some("b"));

        assert!(state.heard(listed(vec![phone("a")])).reading.is_some());
        assert_eq!(on(&state), Some("a"));
    }

    /// Check again, or another phone: the old walk cannot land (it would
    /// show a's camera roll as b's), is told to stop at its next hundred
    /// files, and its failure is not tried again.
    #[test]
    fn a_walk_nobody_waits_for_cannot_land_and_is_told_to_stop() {
        let leaves: [fn(&mut State); 2] = [
            |state| {
                state.rescan();
            },
            |state| {
                state.choose_device("b".into());
            },
        ];

        for leave in leaves {
            let mut state = state(vec![phone("a"), phone("b")]);
            let old = ticket(&state);
            leave(&mut state);

            assert!(!state.roll_seen(old, 100, None, Phase::Counting));
            assert!(!state.roll_seen(old, 124, None, Phase::ReadingPhotos));
            assert!(!state.roll_seen(old, 124, None, Phase::CheckingEdits));
            assert!(!state.roll_read(old, Err(Need::Unlock)));
            assert!(!state.roll_read(old, Ok(walked(Vec::new()))));
            assert!(matches!(
                state.view().roll,
                Some(RollView::Reading {
                    phase: Phase::Counting,
                    seen: 0,
                    failed: None,
                    ..
                })
            ));
            assert!(state.reading(ticket(&state)).is_some());
        }
    }

    /// The count includes the last few files between hundreds and stays in
    /// sight while Photos and the edits are read.
    #[test]
    fn a_walk_shows_what_it_is_waiting_for_after_the_count() {
        let mut state = state(vec![phone("a")]);
        let ticket = ticket(&state);
        for (phase, count) in [
            (Phase::Counting, 100),
            (Phase::ReadingPhotos, 124),
            (Phase::CheckingEdits, 124),
        ] {
            assert!(state.roll_seen(ticket, count, None, phase));
            let Some(RollView::Reading {
                phase: shown, seen, ..
            }) = state.view().roll
            else {
                panic!("the walk should still be running");
            };
            assert_eq!((shown, seen), (phase, count));
        }
    }

    /// While the walk runs, the photos it has announced are the only ones the
    /// window may ask thumbnails of, so every one of them is kept.
    #[test]
    fn a_walk_keeps_every_photo_it_announced() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, takes_hidden());
        let ticket = ticket(&state);

        // A hundred files with no new photo name the same one again.
        for (seen, latest) in [
            (100, Some("/DCIM/1/A.HEIC")),
            (200, None),
            (300, Some("/DCIM/1/A.HEIC")),
            (400, Some("/DCIM/1/B.HEIC")),
        ] {
            assert!(state.roll_seen(ticket, seen, latest.map(String::from), Phase::Counting));
        }

        let Some(Roll::Reading { announced, .. }) = state.reading(ticket) else {
            panic!("the walk should still be running");
        };

        assert_eq!(announced, &["/DCIM/1/A.HEIC", "/DCIM/1/B.HEIC"]);
    }

    /// The window states what the next run will do. What the last one did
    /// cannot stay in front of that once the question has changed.
    #[test]
    fn looking_again_puts_the_last_run_away() {
        let mut state = state(vec![phone("a")]);
        read(&mut state, Vec::new());
        state.run = Some(Run::Finished(finished()));

        assert!(state.rescan().reading.is_some());
        assert!(state.run.is_none());
    }

    #[test]
    fn a_running_copy_is_not_replaced_behind_its_back() {
        let mut state = state(vec![phone("a"), phone("b")]);
        start(&mut state);

        assert!(state.start_import().is_none());
        assert_eq!(state.choose_device("b".into()).reading, None);
        assert_eq!(state.rescan(), Next::default());
        assert_eq!(state.choose_destination("/tmp/y".into()).folder, None);
        state.set_range(Range::Last { days: 7 });
        state.set_favorites_only(true);
        assert_eq!(
            state.folder_for(&Setting::Takes(Takes::read_0_1_0("photos"))),
            Ok(None)
        );
        assert_eq!(
            state.folder_for(&Setting::Layout("{name}".into())),
            Ok(None)
        );

        // None of those may drop the job: it holds the only handle that can
        // stop the workers still reading the phone.
        assert!(matches!(
            &state.run,
            Some(Run::Copying {
                progress: Progress { total: 1, .. },
                ..
            })
        ));
        assert_eq!(on(&state), Some("a"));
        assert!(matches!(state.view().roll, Some(RollView::Done { .. })));
        assert!(state.range == Range::Everything);
        assert!(!state.favorites_only);
        let settings = &state.folder.facts().expect("the folder is open").settings;
        assert!(settings.takes == Takes::EVERYTHING);
        assert_eq!(settings.layout, default_layout());
    }

    #[test]
    fn unplugging_a_phone_forgets_what_its_camera_roll_said() {
        let mut state = state(vec![phone("a")]);
        let ticket = ticket(&state);
        assert!(state.roll_read(ticket, Err("device socket io failed".to_string().into())));

        // Replugging must look again rather than show the old failure for ever.
        state.heard(listed(vec![]));
        assert!(state.phone.is_none());
        assert!(state.heard(listed(vec![phone("a")])).reading.is_some());
    }

    #[test]
    fn nothing_is_importable_without_a_phone_a_folder_and_something_new() {
        let mut state = state(vec![]);
        assert!(state.start_import().is_none());

        state.heard(listed(vec![waiting("a", Need::Unlock)]));
        assert!(state.start_import().is_none());

        let file = media("/DCIM/100APPLE/IMG_0001.HEIC", 1);
        state.heard(listed(vec![phone("a")]));
        read(&mut state, vec![file.clone()]);
        assert!(state.start_import().is_none());

        open(&mut state, folder(HashSet::from([key(&file)])));
        assert!(state.start_import().is_none());

        state.land_folder(Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        let import = state.start_import().expect("the copy should start");
        assert_eq!((import.udid.as_str(), import.media.len()), ("a", 1));
        assert!(state.copying());
    }

    /// The phone being copied has left, or usbmuxd has: the workers would
    /// spend every attempt and a timeout on every file that is left.
    #[test]
    fn a_copy_stops_when_its_phone_goes() {
        for gone in [
            listed(vec![phone("b")]),
            Devices::Unavailable {
                reason: "usbmuxd is unreachable".into(),
            },
        ] {
            let mut state = state(vec![phone("a"), phone("b")]);
            let cancel = start(&mut state);

            state.heard(gone);
            assert!(stopped(&cancel));
            assert!(state.phone.is_none());
        }
    }

    #[test]
    fn a_copy_whose_phone_left_says_so() {
        let ended = |unplug: bool, report: Report| {
            let mut state = state(vec![phone("a")]);
            start(&mut state);
            if unplug {
                state.heard(listed(vec![]));
            }
            state.copied(report, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));
            match &state.run {
                Some(Run::Finished(report)) => {
                    // The details are pasted into a problem report: they say
                    // what the window says.
                    assert_eq!(
                        report.details.contains("Ended: the iPhone was unplugged"),
                        matches!(report.end, End::Unplugged)
                    );
                    assert_eq!(
                        report.details.contains("Not copied: 0"),
                        report.trouble.is_none()
                    );
                    (report.end.clone(), report.trouble.is_some())
                }
                _ => panic!("the run did not finish"),
            }
        };
        let stopped = Report {
            end: End::Stopped,
            ..finished()
        };
        let lost = Report {
            trouble: Some(Trouble(vec![(
                "IMG_0001.HEIC".into(),
                "the device is gone".into(),
            )])),
            ..finished()
        };
        let full = Report {
            end: End::Full,
            ..finished()
        };

        assert!(matches!(
            ended(true, stopped.clone()),
            (End::Unplugged, false)
        ));
        assert!(matches!(ended(true, lost.clone()), (End::Unplugged, false)));
        assert!(matches!(ended(true, finished()), (End::Done, false)));
        assert!(matches!(ended(true, full), (End::Full, false)));
        // What the folder said is the news, not the cable.
        let failed = Report {
            end: End::Failed {
                reason: "the disk is gone".into(),
            },
            ..lost.clone()
        };
        assert!(matches!(ended(true, failed), (End::Failed { .. }, true)));
        assert!(matches!(ended(false, stopped), (End::Stopped, false)));
        assert!(matches!(ended(false, lost), (End::Done, true)));
    }

    /// A copy of phone a whose cable came out, as it lands.
    fn pulled(state: &mut State, end: End) {
        start(state);
        state.heard(listed(vec![]));
        state.copied(
            Report { end, ..finished() },
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::new())),
        );
    }

    fn reported(state: &State) -> bool {
        matches!(state.run, Some(Run::Finished(_)))
    }

    /// Another phone would put a report that left some away unseen, so it
    /// waits to be chosen; once chosen, the report goes.
    #[test]
    fn another_phone_waits_while_a_report_waits_for_its_own() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Stopped);

        state.heard(listed(vec![phone("b")]));
        assert_eq!(on(&state), None);
        assert!(reported(&state));
        assert!(matches!(
            state.view().source,
            Source::Listed { chosen: None, .. }
        ));

        state.choose_device("b".into());
        assert_eq!(on(&state), Some("b"));
        assert!(!reported(&state));
    }

    /// A report of a run that did all of it waits for nothing.
    #[test]
    fn another_phone_puts_a_finished_report_away() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Done);

        state.heard(listed(vec![phone("b")]));
        assert_eq!(on(&state), Some("b"));
        assert!(!reported(&state));
    }

    /// The report's phone back, but locked: the window is about it, not about
    /// another phone that is ready.
    #[test]
    fn a_report_shows_its_own_phone_while_it_waits() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Stopped);

        state.heard(listed(vec![phone("b"), waiting("a", Need::Unlock)]));
        assert_eq!(on(&state), None);
        assert!(matches!(
            state.view().source,
            Source::Listed { chosen: Some(Device::Waiting { ref udid, .. }), .. } if udid == "a"
        ));
    }

    #[test]
    fn the_report_phone_is_taken_first() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Stopped);

        state.heard(listed(vec![phone("b"), phone("a")]));
        assert_eq!(on(&state), Some("a"));
        assert!(reported(&state));
    }

    /// Its Continue is the next run, once the camera roll is read again.
    #[test]
    fn a_run_that_left_some_keeps_its_report_when_its_phone_is_back() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Stopped);

        state.heard(listed(vec![waiting("a", Need::Unlock)]));
        assert!(reported(&state));
        state.heard(listed(vec![phone("a")]));
        read(&mut state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);

        assert!(matches!(
            state.run,
            Some(Run::Finished(Report {
                end: End::Unplugged,
                ..
            }))
        ));
        assert!(state.start_import().is_some());
    }

    #[test]
    fn a_run_that_did_all_of_it_is_over_when_its_phone_is_read_again() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Done);

        state.heard(listed(vec![phone("a")]));
        assert!(reported(&state));
        read(&mut state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);
        assert!(!reported(&state));
    }

    fn folder_of(state: &State, udid: &str) -> Option<PathBuf> {
        state.folders.get(&phone_key(udid)).cloned()
    }

    /// Choosing a folder while on a phone, or importing, pairs them.
    #[test]
    fn a_phone_keeps_the_folder_it_imports_into() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        assert_eq!(folder_of(&state, "a"), Some("/tmp/x".into()));

        state.choose_destination("/tmp/y".into());
        assert_eq!(folder_of(&state, "a"), Some("/tmp/y".into()));
    }

    #[test]
    fn taking_a_phone_opens_its_folder() {
        let mut state = state(vec![phone("a"), phone("b")]);
        open(&mut state, folder(HashSet::new()));
        state.folders.insert(phone_key("b"), "/tmp/b".into());

        assert_eq!(
            state.choose_device("b".into()).folder.map(|(path, _)| path),
            Some("/tmp/b".into())
        );
        assert!(matches!(&state.folder, Folder::Opening(path) if path == Path::new("/tmp/b")));

        // Back to a: its folder again.
        state.land_folder(Path::new("/tmp/b"), Ok(folder(HashSet::new())));
        assert_eq!(
            state.choose_device("a".into()).folder.map(|(path, _)| path),
            Some("/tmp/x".into())
        );
    }

    /// One click for a new iPhone that goes on with the same library; a
    /// choice for a second person's.
    #[test]
    fn a_phone_never_imported_is_offered_the_folder_in_use() {
        let mut state = state(vec![phone("a"), phone("b")]);
        open(&mut state, folder(HashSet::new()));

        assert_eq!(state.choose_device("b".into()).folder, None);
        assert!(matches!(
            &state.folder,
            Folder::Unset { suggested: Some(path) } if path == Path::new("/tmp/x")
        ));
    }

    /// The folder remembered from before phones had one is everybody's.
    #[test]
    fn before_any_phone_has_a_folder_the_one_in_use_is_kept() {
        let mut state = state(vec![phone("a"), phone("b")]);
        open(&mut state, folder(HashSet::new()));
        state.folders.clear();

        assert_eq!(state.choose_device("b".into()).folder, None);
        assert!(matches!(state.folder, Folder::Known { .. }));
    }

    /// Phones come and go while a copy runs: none of them takes the window,
    /// the folder or the run from it, and when it ends its own phone is
    /// taken first, with its report.
    #[test]
    fn phones_switched_during_a_copy_wait_for_its_end() {
        let mut state = state(vec![phone("a")]);
        state.folders.insert(phone_key("b"), "/tmp/b".into());
        start(&mut state);

        // b arrives, and is chosen: refused.
        assert_eq!(
            state.heard(listed(vec![phone("a"), phone("b")])),
            Next::default()
        );
        assert_eq!(state.choose_device("b".into()), Next::default());
        assert_eq!(on(&state), Some("a"));

        // a's cable comes out, and goes back in, before the copy has wound down.
        state.heard(listed(vec![phone("b")]));
        assert_eq!(
            state.heard(listed(vec![phone("b"), phone("a")])),
            Next::default()
        );
        assert_eq!(on(&state), None);
        assert!(matches!(state.folder, Folder::Known { .. }));

        let Next { reading, folder } = state.copied(
            Report {
                end: End::Stopped,
                ..finished()
            },
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::new())),
        );
        assert_eq!(reading.map(|(udid, _)| udid), Some("a".into()));
        assert_eq!(folder, None);
        assert!(matches!(
            state.run,
            Some(Run::Finished(Report {
                end: End::Unplugged,
                ..
            }))
        ));
    }

    /// Only b is left when the copy of a ends: the report waits for a, and
    /// choosing b takes b with its folder.
    #[test]
    fn a_copy_whose_phone_left_waits_for_it_beside_the_phone_that_stayed() {
        let mut state = state(vec![phone("a"), phone("b")]);
        state.folders.insert(phone_key("b"), "/tmp/b".into());
        start(&mut state);
        state.heard(listed(vec![phone("b")]));

        let next = state.copied(
            Report {
                end: End::Stopped,
                ..finished()
            },
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::new())),
        );
        assert_eq!(next, Next::default());
        assert!(reported(&state));

        let Next { reading, folder } = state.choose_device("b".into());
        assert_eq!(reading.map(|(udid, _)| udid), Some("b".into()));
        assert_eq!(folder.map(|(path, _)| path), Some("/tmp/b".into()));
        assert!(state.run.is_none());
    }

    /// The same folder dropped while it opens: two reads, and the second
    /// lands after Options changed it.
    #[test]
    fn a_second_read_of_the_open_folder_keeps_what_changed_since() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        change_setting(&mut state, Setting::Takes(Takes::read_0_1_0("photos"))).unwrap();

        state.land_folder(Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        assert_eq!(
            state.folder.facts().map(|facts| facts.settings.takes),
            Some(Takes::read_0_1_0("photos"))
        );
    }

    /// Files lost while the phone stayed: once it is back, they are what
    /// Continue fetches.
    #[test]
    fn a_run_that_lost_files_keeps_its_continue_after_a_replug() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);
        let lost = Report {
            trouble: Some(Trouble(vec![(
                "IMG_0001.HEIC".into(),
                "the file vanished".into(),
            )])),
            ..finished()
        };
        state.copied(lost, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));

        state.heard(listed(vec![]));
        state.heard(listed(vec![phone("a")]));
        read(&mut state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);

        assert!(matches!(
            &state.run,
            Some(Run::Finished(Report {
                trouble: Some(_),
                ..
            }))
        ));
        assert!(state.start_import().is_some());
    }

    /// The restart that ends an install would end the copy with it.
    #[test]
    fn no_import_starts_while_an_update_installs() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(&mut state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);

        state.found("0.3.1".into(), true);
        let ticket = state.start_download().unwrap();
        assert!(state.downloaded(ticket));
        assert!(state.start_import().is_none());
    }

    fn stage(state: &State) -> Option<Stage> {
        state.view().updates.newer.map(|newer| newer.stage)
    }

    /// A cancelled download is offered again, and what it says afterwards,
    /// even that it finished, is about a download nobody waits for.
    #[test]
    fn a_cancelled_download_cannot_land() {
        let mut state = state(Vec::new());
        state.found("0.3.1".into(), true);
        let first = state.start_download().unwrap();
        state.downloading(first, 10, Some(100));
        assert_eq!(
            stage(&state),
            Some(Stage::Downloading {
                got: 10,
                total: Some(100),
                ticket: first
            })
        );

        state.cancel_update();
        assert_eq!(stage(&state), Some(Stage::Offered));
        assert!(!state.fetching(first));

        let second = state.start_download().unwrap();
        state.downloading(first, 99, Some(100));
        state.download_failed(first, "No connection");
        assert!(!state.downloaded(first));
        assert_eq!(
            stage(&state),
            Some(Stage::Downloading {
                got: 0,
                total: None,
                ticket: second
            })
        );
        assert!(state.downloaded(second));
        assert_eq!(stage(&state), Some(Stage::Installing));
    }

    /// A failed download can be tried again; a failed install is fetched by
    /// hand, as is an update this copy cannot install at all.
    #[test]
    fn a_failed_download_is_tried_again_and_a_failed_install_is_fetched_by_hand() {
        let mut state = state(Vec::new());
        state.found("0.3.1".into(), true);
        let ticket = state.start_download().unwrap();
        state.download_failed(ticket, "No connection");
        assert_eq!(
            stage(&state),
            Some(Stage::Retry {
                reason: "No connection".into()
            })
        );

        let ticket = state.start_download().unwrap();
        assert!(state.downloaded(ticket));
        state.install_failed();
        assert_eq!(
            stage(&state),
            Some(Stage::Manual {
                reason: Some("Could not install".into())
            })
        );
        assert_eq!(state.start_download(), None);

        let mut portable = super::State::new(None, None, HashMap::new(), true);
        portable.found("0.3.1".into(), false);
        assert_eq!(stage(&portable), Some(Stage::Manual { reason: None }));
        assert_eq!(portable.start_download(), None);
    }

    /// A second check finds the same update: the one already there stays.
    #[test]
    fn an_update_found_again_keeps_its_stage() {
        let mut state = state(Vec::new());
        state.found("0.3.1".into(), true);
        let ticket = state.start_download().unwrap();
        state.found("0.3.1".into(), true);
        assert!(state.fetching(ticket));
    }

    /// An import cancels a download and hides the offer while it runs: the
    /// install would end the copy. The offer is back once it is done.
    #[test]
    fn no_update_work_runs_beside_a_copy() {
        let mut state = state(vec![phone("a")]);
        state.found("0.3.1".into(), true);
        let ticket = state.start_download().unwrap();
        start(&mut state);

        assert!(!state.fetching(ticket));
        assert_eq!(stage(&state), None);
        assert_eq!(state.start_download(), None);

        state.copied(
            finished(),
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::new())),
        );
        assert_eq!(stage(&state), Some(Stage::Offered));
    }

    /// Turned off, an offer hides; a download under way stays in sight.
    #[test]
    fn turning_the_check_off_hides_an_offer() {
        let mut state = state(Vec::new());
        assert!(!state.set_update_check(false));
        state.found("0.3.1".into(), true);
        assert_eq!(stage(&state), None);
        assert!(!state.set_update_check(true));
        let ticket = state.start_download().unwrap();
        state.set_update_check(false);
        assert_eq!(
            stage(&state),
            Some(Stage::Downloading {
                got: 0,
                total: None,
                ticket
            })
        );
    }

    /// Read, then locked: the button would start a copy that cannot read.
    #[test]
    fn a_phone_that_locks_after_its_read_cannot_start_an_import() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(&mut state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);

        state.heard(listed(vec![waiting("a", Need::Unlock)]));
        assert!(state.start_import().is_none());
    }

    /// The report waited for a; b is there, and a folder is chosen: the
    /// report goes, b is taken and read, and the folder is b's.
    #[test]
    fn choosing_a_folder_while_a_report_waits_takes_the_phone_there() {
        let mut state = state(vec![phone("a")]);
        pulled(&mut state, End::Stopped);
        state.heard(listed(vec![phone("b")]));
        assert_eq!(on(&state), None);

        let next = state.choose_destination("/tmp/y".into());
        assert_eq!(next.folder.map(|(path, _)| path), Some("/tmp/y".into()));
        assert!(next.reading.is_some());
        assert_eq!(on(&state), Some("b"));
        assert!(!reported(&state));
        assert_eq!(folder_of(&state, "b"), Some("/tmp/y".into()));
        assert!(matches!(&state.folder, Folder::Opening(path) if path == Path::new("/tmp/y")));
    }

    /// The drive went with the cable: no report to wait behind, so the phone
    /// that is there is taken, and the window can ask for a folder.
    #[test]
    fn a_report_beside_a_broken_folder_waits_for_nothing() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);
        state.heard(listed(vec![]));
        state.copied(
            Report {
                end: End::Stopped,
                ..finished()
            },
            "",
            Path::new("/tmp/x"),
            Err("cannot find the folder".into()),
        );

        state.heard(listed(vec![phone("b")]));
        assert_eq!(on(&state), Some("b"));
    }

    /// Two phones, the second one copying. Tapping Trust on the first must
    /// not take the window, or the unplug rule, away from the copy.
    #[test]
    fn a_copy_keeps_its_phone_when_another_becomes_ready() {
        let mut state = state(vec![waiting("a", Need::Trust), phone("b")]);
        assert_eq!(on(&state), Some("b"));
        let cancel = start(&mut state);

        assert_eq!(
            state.heard(listed(vec![phone("a"), phone("b")])).reading,
            None
        );
        assert_eq!(on(&state), Some("b"));

        state.heard(listed(vec![phone("a")]));
        assert!(stopped(&cancel));
    }

    #[test]
    fn a_chosen_phone_is_read_once_it_is_trusted() {
        let mut state = state(vec![waiting("a", Need::Trust)]);
        assert_eq!(state.choose_device("a".into()).reading, None);
        assert!(state.view().roll.is_none());

        let reading = state.heard(listed(vec![phone("a")])).reading;
        assert_eq!(reading, Some(("a".into(), ticket(&state))));
    }

    /// A locked phone fails its walk until it is unlocked. The failure is
    /// shown while it lasts, and goes as soon as a walk gets through.
    #[test]
    fn a_failed_reading_is_tried_again_and_its_failure_clears() {
        let mut state = state(vec![phone("a")]);
        let ticket = ticket(&state);

        assert!(state.roll_seen(ticket, 124, None, Phase::CheckingEdits));
        assert!(state.roll_read(ticket, Err(Need::Unlock)));
        assert!(matches!(
            state.view().roll,
            Some(RollView::Reading {
                failed: Some(_),
                ..
            })
        ));

        assert!(state.roll_seen(ticket, 100, None, Phase::Counting));
        assert!(matches!(
            state.view().roll,
            Some(RollView::Reading {
                phase: Phase::Counting,
                seen: 100,
                failed: None,
                ..
            })
        ));
    }

    /// A copy is never put away by a reading: its cancel flag is the only way
    /// to stop it. No path starts a reading during a copy today; this keeps
    /// it so if one does.
    #[test]
    fn a_reading_that_lands_during_a_copy_leaves_the_copy() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);
        state.phone.as_mut().unwrap().roll = None;
        state.start_reading();
        read(&mut state, Vec::new());
        assert!(state.copying());
    }

    /// Choosing the folder we can already see reads nothing again. One that
    /// broke is read again: the person may have fixed it.
    #[test]
    fn the_same_folder_again_does_nothing_unless_it_is_broken() {
        let mut state = State::new(None, None, HashMap::new(), true);
        open(&mut state, folder(HashSet::new()));
        assert_eq!(state.choose_destination("/tmp/x".into()).folder, None);
        assert!(matches!(state.folder, Folder::Known { .. }));

        state.land_folder(Path::new("/tmp/x"), Err("cannot read the folder".into()));
        assert_eq!(
            state
                .choose_destination("/tmp/x".into())
                .folder
                .map(|(path, _)| path),
            Some("/tmp/x".into())
        );
        assert!(matches!(state.folder, Folder::Opening(_)));
    }

    #[test]
    fn an_open_that_lands_after_another_choice_is_dropped() {
        let mut state = State::new(None, None, HashMap::new(), true);
        state.choose_destination("/tmp/x".into());
        state.choose_destination("/tmp/y".into());

        state.land_folder(Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        assert!(matches!(&state.folder, Folder::Opening(path) if path == Path::new("/tmp/y")));
    }

    /// A month and year the wrong way round show in the example before the
    /// first import freezes them.
    #[test]
    fn a_folder_shows_what_its_layout_names_a_photo() {
        let mut state = State::new(None, None, HashMap::new(), true);
        open(&mut state, folder(HashSet::new()));
        let example = |state: &State| match state.view().folder {
            FolderView::Known { example, .. } => example,
            _ => panic!("the folder is read"),
        };

        change_setting(
            &mut state,
            Setting::Layout("{taken:%Y}/{taken:%m}/{name}".into()),
        )
        .unwrap();
        assert_eq!(example(&state), "2026/09/IMG_0001.HEIC");
        change_setting(
            &mut state,
            Setting::Layout("{taken:%m}/{taken:%Y}/{name}".into()),
        )
        .unwrap();
        assert_eq!(example(&state), "09/2026/IMG_0001.HEIC");
    }

    /// The files already in the folder were named with its layout; a new one
    /// would name what comes next another way.
    #[test]
    fn a_layout_is_refused_once_the_folder_has_keys() {
        let mut state = State::new(None, None, HashMap::new(), true);
        open(&mut state, folder(HashSet::new()));
        assert_eq!(
            change_setting(&mut state, Setting::Layout("{mtime:%Y}/{name}".into())),
            Ok(Some("/tmp/x".into()))
        );
        // Spelled as the window shows it, so a preset reads as that preset.
        assert!(matches!(
            state.view().folder,
            FolderView::Known { layout, .. } if layout == "{taken:%Y}/{name}"
        ));

        let mut state = State::new(None, None, HashMap::new(), true);
        open(
            &mut state,
            folder(HashSet::from([key(&media("/DCIM/a", 1))])),
        );
        assert_eq!(
            change_setting(&mut state, Setting::Layout("{mtime:%Y}/{name}".into())),
            Err("Files here are already named this way.")
        );
        assert!(matches!(
            state.view().folder,
            FolderView::Known { frozen: true, .. }
        ));
        assert_eq!(
            state
                .folder
                .facts()
                .map(|facts| facts.settings.layout.clone()),
            Some(default_layout())
        );
    }

    /// A name from somewhere else is made one every folder can hold, and
    /// one that already is stays as it was.
    #[test]
    fn a_name_is_made_one_any_folder_can_hold() {
        for plain in [
            "IMG_0001.HEIC",
            "Beach day (2).jpg",
            "été.png",
            ".hidden.jpg",
        ] {
            assert_eq!(portable(plain), plain);
        }

        assert_eq!(portable("what?.jpg"), "what_.jpg");
        assert_eq!(portable("2024:05:01 party.jpg"), "2024_05_01 party.jpg");
        assert_eq!(portable(r#"a<b>c"d|e*f\g/h.jpg"#), "a_b_c_d_e_f_g_h.jpg");
        assert_eq!(portable("tab\there.jpg"), "tab_here.jpg");
        assert_eq!(portable("trailing. . "), "trailing");
        assert_eq!(portable("con.jpg"), "_con.jpg");
        assert_eq!(portable("LPT1"), "_LPT1");
        assert_eq!(portable("console.jpg"), "console.jpg");
        for nothing in ["", " ", ".", "..", " . . "] {
            assert_eq!(portable(nothing), "", "{nothing:?}");
        }

        // Whatever comes out is a name the folder takes, under any layout.
        for odd in [
            "what?.jpg",
            "../../etc/passwd",
            "C:\\Users\\me\\x.jpg",
            "/absolute.jpg",
            "nul",
            "aux.tar.gz",
            "a\u{0}b.jpg",
            "ends with a dot.",
            "~",
        ] {
            let name = portable(odd);
            assert!(check_name(&name).is_ok(), "{odd:?} became {name:?}");
            assert!(!name.contains('/'), "{odd:?} became {name:?}");
            let rendered = render("{taken:%Y}/{taken:%m}/{name}", &name, specimen());
            assert!(check_name(&rendered).is_ok(), "{rendered:?}");
        }
    }

    /// A name longer than a disk takes is cut, keeping the date in front and
    /// the extension, and is cut the same way every time.
    #[test]
    fn a_name_too_long_for_a_disk_is_cut_to_fit() {
        let layout = "{taken:%Y}/{taken:%m}/{taken:%Y-%m-%d}_{name}";
        assert_eq!(
            render(layout, "IMG_0001.HEIC", specimen()),
            "2026/09/2026-09-02_IMG_0001.HEIC"
        );

        for long in [
            format!("{}.jpg", "a".repeat(400)),
            format!("{}.jpg", "日本".repeat(200)),
            "x".repeat(400),
            format!("{}. . .jpg", "b".repeat(300)),
            format!("{}.{}", "c".repeat(300), "d".repeat(40)),
        ] {
            let rendered = render(layout, &long, specimen());
            let last = rendered.rsplit('/').next().unwrap();

            assert!(last.len() <= NAME_BYTES, "{} bytes", last.len());
            assert!(last.starts_with("2026-09-02_"), "{last}");
            assert!(check_name(&rendered).is_ok(), "{rendered}");
            assert_eq!(rendered, render(layout, &long, specimen()));
            if long.ends_with(".jpg") {
                assert!(last.ends_with(".jpg"), "{last}");
            }
        }
    }

    /// The last view with the new run is the view: what `progressed` sends.
    #[test]
    fn progress_changes_nothing_but_the_run() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);
        let mut sent = state.view();
        state.progress(Progress {
            done: 1,
            total: 1,
            bytes: 1,
            total_bytes: 1,
            eta: Some(3),
            latest: Some(media("/DCIM/100APPLE/IMG_0001.HEIC", 1).print()),
        });
        state.patch_run(&mut sent);
        assert_eq!(
            serde_json::to_value(sent).unwrap(),
            serde_json::to_value(state.view()).unwrap()
        );
    }

    /// What Rust sends, one sample of each shape, checked against the
    /// window's `Flow` type by `pnpm check` through `src/lib/flow.sent.ts`.
    /// A renamed field or a new variant fails here until the file is written
    /// again with `ROLLPORT_WRITE_SENT=1 cargo test`, and then fails the
    /// window's check until `flow.ts` says the same.
    #[test]
    fn the_window_is_sent_what_its_types_say() {
        // Long ago, so no preset's count moves as the days go by.
        let roll = || {
            vec![
                Media::at("/DCIM/100APPLE/IMG_0001.HEIC", "2001-01-01 10:00:00"),
                Media {
                    kind: Kind::LiveVideo,
                    ..Media::at("/DCIM/100APPLE/IMG_0001.MOV", "2001-01-01 10:00:00")
                },
                Media::at("/DCIM/100APPLE/IMG_0002.MOV", "2001-01-02 10:00:00"),
                Media {
                    hidden: true,
                    ..Media::at("/DCIM/100APPLE/IMG_0004.HEIC", "2001-01-04 10:00:00")
                },
                Media {
                    name: "IMG_E0003.JPG".into(),
                    ..Media::at(
                        "/PhotoData/Mutations/DCIM/100APPLE/IMG_0003/Adjustments/FullSizeRender.jpg",
                        "2001-01-03 10:00:00",
                    )
                },
            ]
        };
        let ready = |end: Option<End>| {
            let mut state = state(vec![phone("a")]);
            open(&mut state, folder(HashSet::new()));
            read(&mut state, roll());
            if let Some(end) = end {
                state.start_import().expect("the copy should start");
                // Another import holding the folder is found before any file.
                let imported = if matches!(end, End::Busy) { 0 } else { 12 };
                let report = Report {
                    end,
                    imported,
                    newest: vec![roll()[0].print()],
                    ..finished()
                };
                state.copied(report, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));
            }
            state
        };
        let mut samples: Vec<State> = Vec::new();

        samples.push(State::new(None, None, HashMap::new(), true));
        let mut unavailable = State::new(Some("/tmp/x".into()), None, HashMap::new(), false);
        unavailable.heard(Devices::Unavailable {
            reason: "usbmuxd is unreachable".into(),
        });
        samples.push(unavailable);
        for need in [
            Need::Trust,
            Need::Unlock,
            Need::Replug,
            Need::Failed {
                reason: "no answer in time".into(),
            },
        ] {
            samples.push(state(vec![waiting("a", need.clone()), phone("b")]));
            // The phone in use, waiting, with a folder: its prompt.
            let mut chosen = state(vec![waiting("a", need)]);
            open(&mut chosen, folder(HashSet::new()));
            samples.push(chosen);
        }
        samples.push(State::new(
            None,
            Some("/tmp/x".into()),
            HashMap::new(),
            true,
        ));
        let mut broken = state(vec![phone("a")]);
        broken.choose_destination("/tmp/x".into());
        broken.land_folder(Path::new("/tmp/x"), Err("permission denied".into()));
        samples.push(broken);

        let mut reading = state(vec![phone("a")]);
        open(&mut reading, folder(HashSet::new()));
        let at = ticket(&reading);
        reading.roll_seen(
            at,
            100,
            Some("/DCIM/100APPLE/IMG_0001.HEIC".into()),
            Phase::Counting,
        );
        reading.roll_read(at, Err(Need::Unlock));
        samples.push(reading);

        // Counting, in a folder that takes the Hidden album, so the photo
        // just found is sent.
        let mut counting = state(vec![phone("a")]);
        open(&mut counting, takes_hidden());
        let at = ticket(&counting);
        counting.roll_seen(
            at,
            100,
            Some("/DCIM/100APPLE/IMG_0001.HEIC".into()),
            Phase::Counting,
        );
        samples.push(counting);

        for phase in [Phase::ReadingPhotos, Phase::CheckingEdits] {
            let mut checking = state(vec![phone("a")]);
            open(&mut checking, folder(HashSet::new()));
            checking.roll_seen(ticket(&checking), 124, None, phase);
            samples.push(checking);
        }

        let mut failed = state(vec![phone("a")]);
        open(&mut failed, folder(HashSet::new()));
        let at = ticket(&failed);
        failed.roll_read(at, Err("AFC refused the connection".to_string().into()));
        samples.push(failed);

        // Without Photos' record, a folder that leaves the Hidden album.
        let mut blocked = state(vec![phone("a")]);
        open(&mut blocked, folder(HashSet::new()));
        let at = ticket(&blocked);
        blocked.roll_read(at, Ok(unread_photos(roll())));
        samples.push(blocked);

        let mut favorites = state(vec![phone("a")]);
        open(&mut favorites, folder(HashSet::new()));
        let mut photos = roll();
        photos[2].favorite = true;
        read(&mut favorites, photos);
        favorites.set_favorites_only(true);
        samples.push(favorites);

        // Up to date, in a folder that has imported, between two days.
        let mut current = state(vec![phone("a")]);
        let mut facts = folder(roll().iter().map(key).collect());
        facts.last = Some(978_300_000);
        facts.network = true;
        open(&mut current, facts);
        read(&mut current, roll());
        let day = |d| chrono::NaiveDate::from_ymd_opt(2001, 1, d).unwrap();
        current.set_range(Range::Between {
            from: day(1),
            to: day(2),
        });
        samples.push(current);

        // A report whose phone has gone.
        let mut gone = ready(Some(End::Done));
        gone.heard(listed(Vec::new()));
        samples.push(gone);

        let mut undated = state(vec![phone("a")]);
        open(&mut undated, takes_hidden());
        let at = ticket(&undated);
        undated.roll_read(at, Ok(unread_photos(roll())));
        samples.push(undated);

        let mut missed = state(vec![phone("a")]);
        open(&mut missed, folder(HashSet::new()));
        let at = ticket(&missed);
        missed.roll_read(
            at,
            Ok(Walked {
                missed: 2,
                ..walked(roll())
            }),
        );
        samples.push(missed);

        let mut offered = ready(None);
        offered.found("9.9.9".into(), true);
        samples.push(offered);
        let mut downloading = ready(None);
        downloading.found("9.9.9".into(), true);
        let at = downloading.start_download().unwrap();
        downloading.downloading(at, 10, Some(100));
        samples.push(downloading);
        let mut installing = ready(None);
        installing.found("9.9.9".into(), true);
        let at = installing.start_download().unwrap();
        installing.downloaded(at);
        samples.push(installing);
        let mut retry = ready(None);
        retry.found("9.9.9".into(), true);
        let at = retry.start_download().unwrap();
        retry.download_failed(at, "the network went away");
        samples.push(retry);
        let mut manual = ready(None);
        manual.found("9.9.9".into(), false);
        samples.push(manual);

        // Two files left, one a worker that stopped before it said which.
        let mut lost = ready(None);
        lost.start_import().expect("the copy should start");
        let report = Report {
            imported: 10,
            trouble: Some(Trouble(vec![
                ("".into(), "the copy stopped unexpectedly".into()),
                ("IMG_0002.MOV".into(), "timed out".into()),
            ])),
            ..finished()
        };
        lost.copied(report, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        samples.push(lost);

        // A copy whose phone left while another stays: none is chosen until
        // the copy winds down.
        let mut other = ready(None);
        other.start_import().expect("the copy should start");
        other.heard(listed(vec![phone("b")]));
        samples.push(other);

        // Before its first tick: no rate, nothing landed.
        let mut starting = ready(None);
        starting.start_import().expect("the copy should start");
        samples.push(starting);

        let mut unknown = ready(None);
        unknown.found("9.9.9".into(), true);
        let at = unknown.start_download().unwrap();
        unknown.downloading(at, 1 << 20, None);
        samples.push(unknown);
        let mut refused = ready(None);
        refused.found("9.9.9".into(), true);
        let at = refused.start_download().unwrap();
        refused.downloaded(at);
        refused.install_failed();
        samples.push(refused);

        let mut copying = ready(None);
        copying.start_import().expect("the copy should start");
        copying.progress(Progress {
            done: 1,
            total: 3,
            bytes: 1,
            total_bytes: 3,
            eta: Some(5),
            latest: Some(roll()[0].print()),
        });
        samples.push(copying);

        for end in [
            End::Done,
            End::Stopped,
            End::Full,
            End::Unplugged,
            End::Busy,
            End::Failed {
                reason: "the disk went away".into(),
            },
        ] {
            samples.push(ready(Some(end)));
        }
        let mut trouble = ready(None);
        trouble.start_import().expect("the copy should start");
        let report = Report {
            trouble: Some(Trouble(vec![(
                "IMG_0001.HEIC".into(),
                "the file vanished".into(),
            )])),
            ..finished()
        };
        trouble.copied(report, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        samples.push(trouble);

        let sent = serde_json::Value::Array(
            samples
                .iter()
                .map(|state| serde_json::to_value(state.view()).unwrap())
                .collect(),
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/flow.sent.ts");
        if std::env::var_os("ROLLPORT_WRITE_SENT").is_some() {
            let text = format!(
                "// What Rust sends, written by the_window_is_sent_what_its_types_say in\n\
                 // src-tauri/src/state.rs. pnpm check holds it to Flow.\n\
                 import type {{ Flow }} from \"./flow\"\n\n\
                 export const SENT = {} satisfies Flow[]\n",
                serde_json::to_string_pretty(&sent).unwrap()
            );
            std::fs::write(&path, text).unwrap();
        }
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        let json = written
            .split_once("export const SENT = ")
            .and_then(|(_, rest)| rest.rsplit_once(" satisfies"))
            .map(|(json, _)| json)
            .unwrap_or("null");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(json).unwrap(),
            sent,
            "the window's samples are out of date: ROLLPORT_WRITE_SENT=1 cargo test"
        );
    }

    /// A phone locked when Import is pressed leaves no report: its roll is
    /// read again, which says it is locked, and Import comes back once it
    /// opens.
    #[test]
    fn an_import_the_phone_refused_reads_its_roll_again() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);
        let next = state.refused();
        assert!(state.run.is_none());
        let reading = next.reading.expect("the roll is read again");
        state.roll_read(reading.1, Err(Need::Unlock));
        assert!(matches!(
            state.view().roll,
            Some(RollView::Reading {
                failed: Some(Need::Unlock),
                ..
            })
        ));
    }

    /// What `resend` sends for a download's percent: the last view with
    /// the new updates is the view.
    #[test]
    fn a_download_tick_changes_nothing_but_the_updates() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(&mut state, vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1)]);
        state.found("9.9.9".into(), true);
        let ticket = state.start_download().unwrap();
        let mut sent = state.view();
        state.downloading(ticket, 10, Some(100));
        state.patch_updates(&mut sent);
        assert_eq!(
            serde_json::to_value(sent).unwrap(),
            serde_json::to_value(state.view()).unwrap()
        );
    }

    /// Only the phone we are on, and only files the window was told of.
    #[test]
    fn a_print_is_served_only_of_what_the_window_was_told() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        let at = ticket(&state);
        state.roll_seen(
            at,
            1,
            Some("/DCIM/100APPLE/IMG_0001.HEIC".into()),
            Phase::Counting,
        );
        // Seen only by a folder that takes the Hidden album.
        assert!(!state.shows("a", "/DCIM/100APPLE/IMG_0001.HEIC"));
        let secret = Media {
            hidden: true,
            ..media("/DCIM/100APPLE/IMG_0002.HEIC", 1)
        };
        read(
            &mut state,
            vec![media("/DCIM/100APPLE/IMG_0001.HEIC", 1), secret.clone()],
        );
        assert!(state.shows("a", "/DCIM/100APPLE/IMG_0001.HEIC"));
        assert!(!state.shows("a", "/etc/passwd"));
        assert!(!state.shows("b", "/DCIM/100APPLE/IMG_0001.HEIC"));
        // A Hidden-album photo only to a folder that takes the album.
        assert!(!state.shows("a", &secret.path));
        change_setting(
            &mut state,
            Setting::Takes(Takes::EVERYTHING.with_hidden(true)),
        )
        .unwrap();
        assert!(state.shows("a", &secret.path));
    }

    /// A Live Photo's two halves keep one stem when cut.
    #[test]
    fn a_cut_keeps_a_live_photo_together() {
        let stem = |name: String| {
            let rendered = render("{name}", &name, specimen());
            rendered.rsplit_once('.').unwrap().0.to_string()
        };
        for length in [224, 235, 236, 237, 300] {
            let long = "a".repeat(length);
            assert_eq!(
                stem(format!("{long}.HEIC")),
                stem(format!("{long}.MOV")),
                "{length}"
            );
        }
    }

    /// A pattern too long for any name is refused for that, not for {name}.
    #[test]
    fn a_pattern_too_long_says_so() {
        assert_eq!(
            check_layout(&format!("{}_{{name}}", "x".repeat(235))),
            Err("This pattern makes names too long for a disk. Use a shorter one.")
        );
    }

    /// A brace that never closes is text, said once.
    #[test]
    fn a_brace_that_never_closes_is_text() {
        assert_eq!(render("ab{cd", "IMG_0001.HEIC", specimen()), "ab{cd");
        assert_eq!(
            render("{name}_{x", "IMG_0001.HEIC", specimen()),
            "IMG_0001.HEIC_{x"
        );
    }

    /// A file that would not copy may have been deleted on the iPhone since
    /// the count: the roll is read again, so Continue offers what is there.
    #[test]
    fn a_run_that_lost_files_reads_the_roll_again() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);
        let lost = Report {
            trouble: Some(Trouble(vec![(
                "IMG_0001.HEIC".into(),
                "cannot open the file on the iPhone".into(),
            )])),
            ..finished()
        };
        let next = state.copied(lost, "", Path::new("/tmp/x"), Ok(folder(HashSet::new())));
        assert!(next.reading.is_some());

        read(&mut state, Vec::new());
        assert!(state.start_import().is_none());
    }

    /// A folder chosen with no phone in use is the next phone's, not the
    /// folder that phone had before.
    #[test]
    fn a_folder_chosen_before_the_phone_comes_is_its_folder() {
        let mut state = state(Vec::new());
        state.folders.insert(phone_key("a"), "/tmp/old".into());
        open(&mut state, folder(HashSet::new()));
        state.choose_destination("/tmp/chosen".into());
        state.land_folder(Path::new("/tmp/chosen"), Ok(folder(HashSet::new())));

        assert_eq!(state.heard(listed(vec![phone("a")])).folder, None);
        assert_eq!(state.folder.path(), Some(Path::new("/tmp/chosen")));
        assert_eq!(folder_of(&state, "a"), Some("/tmp/chosen".into()));
    }

    /// The folder the app opened with is not a choice: the phone's own wins.
    #[test]
    fn the_folder_opened_at_start_gives_way_to_the_phones() {
        let mut folders = HashMap::new();
        folders.insert(phone_key("a"), PathBuf::from("/tmp/old"));
        let mut state = State::new(None, Some("/tmp/last".into()), folders, true);
        state.land_folder(Path::new("/tmp/last"), Ok(folder(HashSet::new())));

        assert_eq!(
            state
                .heard(listed(vec![phone("a")]))
                .folder
                .map(|(path, _)| path),
            Some("/tmp/old".into())
        );
    }

    /// Before a folder is in use a pick only fills the setup screen; after,
    /// it is taken at once.
    #[test]
    fn a_pick_is_offered_until_a_folder_is_in_use() {
        let mut state = state(Vec::new());
        assert!(state.offer_destination("/tmp/x".into()));
        assert!(matches!(
            &state.folder,
            Folder::Unset { suggested: Some(path) } if path == Path::new("/tmp/x")
        ));
        open(&mut state, folder(HashSet::new()));
        assert!(!state.offer_destination("/tmp/y".into()));
    }

    /// A phone that became ready while another was copied waits for the end
    /// of the copy: the copy's phone is gone, and it holds the only handle.
    #[test]
    fn a_second_phone_is_taken_after_a_copy_of_the_first_ends() {
        let mut state = state(vec![phone("a"), phone("b")]);
        start(&mut state);

        assert_eq!(state.heard(listed(vec![phone("b")])).reading, None);
        assert_eq!(on(&state), None);

        let ended = state.copied(
            finished(),
            "",
            Path::new("/tmp/x"),
            Ok(folder(HashSet::new())),
        );
        assert!(ended.reading.is_some());
        assert_eq!(on(&state), Some("b"));
    }

    /// A drive pulled out during a copy: the folder step says so.
    #[test]
    fn a_failed_read_after_a_copy_makes_the_folder_broken() {
        let mut state = state(vec![phone("a")]);
        start(&mut state);

        state.copied(
            finished(),
            "",
            Path::new("/tmp/x"),
            Err("cannot read the folder".into()),
        );
        assert!(matches!(state.folder, Folder::Broken { .. }));
    }

    fn media(path: &str, size: u64) -> Media {
        Media {
            size,
            kind: Kind::Photo,
            ..Media::at(path, "2026-09-02 15:04:11")
        }
    }

    /// A plain folder at /tmp/x that has taken these files.
    fn folder(keys: HashSet<Key>) -> FolderFacts {
        FolderFacts {
            keys,
            last: None,
            free: u64::MAX,
            network: false,
            settings: Settings::default(),
        }
    }

    fn change_setting(
        state: &mut State,
        setting: Setting,
    ) -> Result<Option<PathBuf>, &'static str> {
        let path = state.folder_for(&setting)?;
        if let Some(path) = &path {
            state.setting_saved(path, setting);
        }
        Ok(path)
    }

    /// /tmp/x is chosen, and read with these facts.
    fn open(state: &mut State, facts: FolderFacts) {
        state.choose_destination("/tmp/x".into());
        state.land_folder(Path::new("/tmp/x"), Ok(facts));
    }

    /// A new folder that was told to take the Hidden album too.
    fn takes_hidden() -> FolderFacts {
        let mut facts = folder(HashSet::new());
        facts.settings.takes = Takes::EVERYTHING.with_hidden(true);
        facts
    }

    /// One photo anybody may see, and a newer one from the Hidden album.
    fn roll_with_a_hidden_photo() -> Vec<Media> {
        vec![
            media("/DCIM/100APPLE/IMG_0001.HEIC", 1),
            Media {
                hidden: true,
                ..Media::at("/DCIM/100APPLE/IMG_0002.HEIC", "2026-09-03 10:00:00")
            },
        ]
    }

    fn hidden_count(state: &State) -> usize {
        match state.view().roll {
            Some(RollView::Done { hidden, .. }) => hidden,
            _ => panic!("the camera roll has not been read"),
        }
    }

    /// Somebody hid them from whoever looks at the iPhone: a folder that has
    /// not been told to take them leaves them there, and does not show them.
    #[test]
    fn hidden_photos_stay_on_the_iphone_until_the_folder_takes_them() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        read(&mut state, roll_with_a_hidden_photo());

        let new = fresh(&state);
        assert_eq!(new.items, 1);
        let prints: Vec<&str> = new.newest.iter().map(|print| print.path.as_str()).collect();
        assert_eq!(prints, ["/DCIM/100APPLE/IMG_0001.HEIC"]);
        // Still counted, for the choice that would take it.
        assert_eq!(hidden_count(&state), 1);

        let import = state.start_import().expect("the copy should start");
        let paths: Vec<&str> = import.media.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["/DCIM/100APPLE/IMG_0001.HEIC"]);
    }

    #[test]
    fn a_folder_that_takes_the_hidden_album_imports_it_with_the_rest() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, takes_hidden());
        read(&mut state, roll_with_a_hidden_photo());

        assert_eq!(fresh(&state).items, 2);
        assert_eq!(hidden_count(&state), 1);
        assert_eq!(
            state
                .start_import()
                .expect("the copy should start")
                .media
                .len(),
            2
        );
    }

    /// The scan shows the photo it just found, but which ones are hidden is
    /// only known once it ends.
    #[test]
    fn nothing_is_shown_while_counting_unless_the_folder_takes_the_hidden_album() {
        let mut state = state(vec![phone("a")]);
        open(&mut state, folder(HashSet::new()));
        let ticket = ticket(&state);
        assert!(state.roll_seen(ticket, 100, Some("/DCIM/1/A.HEIC".into()), Phase::Counting));
        assert!(matches!(
            state.view().roll,
            Some(RollView::Reading { latest: None, .. })
        ));
    }

    /// Which photos are hidden is only in Photos' record. Without it, a
    /// folder that leaves them on the iPhone would get them with the rest.
    #[test]
    fn nothing_is_imported_while_nobody_knows_which_photos_are_hidden() {
        let unread = |facts| {
            let mut state = state(vec![phone("a")]);
            open(&mut state, facts);
            let ticket = ticket(&state);
            state.roll_read(
                ticket,
                Ok(unread_photos(vec![media(
                    "/DCIM/100APPLE/IMG_0001.HEIC",
                    1,
                )])),
            );
            state
        };

        let mut state = unread(folder(HashSet::new()));
        // Any of them could be a hidden one, so none is shown.
        assert!(fresh(&state).newest.is_empty());
        assert!(state.start_import().is_none());
        assert!(!state.copying());

        assert!(unread(takes_hidden()).start_import().is_some());
    }

    /// The Hidden album is written among the kinds, in a word a version from
    /// before it passes over; a folder from then has not said, so it leaves
    /// hidden photos on the iPhone.
    #[test]
    fn a_folder_keeps_whether_it_takes_the_hidden_album() {
        let takes = Takes::read("photos,videos,hidden");
        assert!(takes.hidden());
        assert_eq!(takes.stored(), "photos,videos,hidden");
        assert_eq!(Takes::read(&takes.stored()), takes);

        assert!(!Takes::read("photos,videos").hidden());
        assert!(!Takes::EVERYTHING.hidden());
        // Hidden photos alone take no kind, which is no answer.
        assert_eq!(Takes::read("hidden"), Takes::EVERYTHING.with_hidden(true));

        let json = serde_json::to_string(&takes).unwrap();
        assert_eq!(json, r#"["photos","videos","hidden"]"#);
        assert_eq!(serde_json::from_str::<Takes>(&json).unwrap(), takes);
    }
}
