use std::{
    collections::{HashMap, HashSet},
    fs,
    future::Future,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use idevice::{
    IdeviceError, IdeviceService,
    afc::{AfcClient, errors::AfcError, opcode::AfcFopenMode},
    lockdown::LockdownClient,
    pairing_file::PairingFile,
    provider::IdeviceProvider,
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdDevice, UsbmuxdListenEvent},
};
use tauri::AppHandle;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::mpsc::UnboundedSender,
    task::{AbortHandle, JoinSet},
};
use tokio_stream::StreamExt;

use crate::{
    Context, follow,
    library::{Library, room},
    said,
    state::{
        Batch, Device, Devices, End, Kind, MUTATIONS, Media, Need, Phase, Print, Progress, Report,
        Settings, Trouble, Walked, check_name, extension, here, portable, render, stem,
    },
    with,
};

/// What the camera roll holds: the camera's own files, and what was saved
/// or brought in from elsewhere (GIFs, screenshots, a camera's RAW files from
/// an SD card reader). Not .aae: an edit's recipe, which only Photos can read.
pub const MEDIA: [&str; 20] = [
    "heic", "heif", "jpg", "jpeg", "png", "dng", "mov", "mp4", "m4v", "gif", "tif", "tiff", "webp",
    "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2",
];

/// How long one exchange with the phone may take before we call it dead, and
/// how long a person gets to answer the trust prompt. Both are the CLI's
/// numbers, which were earned against real hardware.
const PATIENCE: Duration = Duration::from_secs(60);
const TRUST: Duration = Duration::from_secs(30);

/// The phone answers, or it does not answer at all. Without a deadline a
/// wedged AFC read hangs the scan or the copy for ever, and the only cure is
/// quitting the app.
async fn within<T, E: std::fmt::Display>(
    what: &str,
    call: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(PATIENCE, call).await {
        Ok(answered) => answered.doing(what),
        Err(_) => Err(format!("{what}: no answer in time")),
    }
}

/// The same, for opening a service, which a locked phone refuses: then the
/// answer is to unlock it, which the window asks for calmly. Questions on a
/// connection that is open never say the phone is locked; see `walk`.
async fn asked<T>(
    what: &str,
    call: impl Future<Output = Result<T, IdeviceError>>,
) -> Result<T, Need> {
    match tokio::time::timeout(PATIENCE, call).await {
        Ok(answered) => answered.map_err(|e| refusal(what, e)),
        Err(_) => Err(format!("{what}: no answer in time").into()),
    }
}

/// Why a question about one file beside /DCIM went unanswered. A silent
/// phone would keep every later question waiting as long; a refusal is this
/// file's.
#[derive(Debug)]
enum Fault {
    Silent(String),
    Refused(String),
}

impl From<Fault> for Need {
    fn from(fault: Fault) -> Need {
        match fault {
            Fault::Silent(reason) | Fault::Refused(reason) => Need::Failed { reason },
        }
    }
}

/// What a refusal asks of the person.
fn refusal(what: &str, e: IdeviceError) -> Need {
    match e {
        IdeviceError::PasswordProtected | IdeviceError::DeviceLocked => Need::Unlock,
        e => format!("{what}: {e}").into(),
    }
}

/// An AFC connection to one phone's filesystem, over usbmuxd.
pub async fn files_of(udid: &str) -> Result<AfcClient, Need> {
    let addr = UsbmuxdAddr::from_env_var().doing("bad usbmuxd address")?;

    let mut muxer = within("usbmuxd is unreachable", addr.connect(0)).await?;

    // A phone that is also paired over Wi-Fi is attached twice under one udid,
    // and `get_device` answers with whichever of the two usbmuxd lists first.
    // The roster only ever offers the cable, so this has to ask for the cable:
    // a camera roll fetched over Wi-Fi is the same work at a fraction of the
    // speed, on a link that drops when the phone sleeps.
    let listed = within("the iPhone is no longer connected", muxer.get_devices()).await?;

    let device = listed
        .into_iter()
        .find(|device| device.udid == udid && device.connection_type == Connection::Usb)
        .ok_or("the iPhone is no longer connected".to_string())?;

    let provider = device.to_provider(addr, "rollport");

    asked("AFC refused the connection", AfcClient::connect(&provider)).await
}

/// The phone's own thumbnail of one camera-roll file: a small JPEG iOS keeps
/// ready. Most files have one; the newest few may not yet, and a Live
/// Photo's clip never does.
pub async fn thumbnail(udid: &str, path: &str) -> Result<Vec<u8>, String> {
    let mut afc = files_of(udid).await.map_err(|need| need.to_string())?;
    let place = format!("/PhotoData/Thumbnails/V2{path}/5005.JPG");

    let mut file = within("no thumbnail", afc.open(place, AfcFopenMode::RdOnly)).await?;
    let read = within("cannot read the thumbnail", file.read_entire()).await;

    // idevice asserts when an open file is dropped without being closed: a
    // panic in a dev build, a leaked descriptor in the one we ship.
    within("cannot close the thumbnail", file.close()).await?;

    read
}

/// Every photo and video in /DCIM, and the edits and iCloud originals Photos
/// keeps under /PhotoData, with what each weighs and when it was taken.
/// Photos' own record is read over a second connection while the walk runs:
/// the walk waits on round trips, the copy of the database on bandwidth.
/// Also whether Photos identified favorites, why the files are undated, and
/// how many edits and originals could not be read.
pub async fn walk(app: &AppHandle, udid: &str, ticket: u64) -> Result<Walked, Need> {
    // A walk that failed or was replaced has no use for the dates, and the
    // database is hundreds of megabytes on the same cable.
    let failed = AtomicBool::new(false);
    let wanted =
        || !failed.load(Ordering::Relaxed) && crate::peek(app, |state| state.reads(ticket));
    let started = Instant::now();
    let mut copied = Pulled::default();
    let photos_done = AtomicBool::new(false);

    let ((walked, walking), (known, dating)) = tokio::join!(
        async {
            let walked = walk_dcim(app, udid, ticket).await;
            let walking = started.elapsed();
            failed.store(walked.is_err(), Ordering::Relaxed);
            if let Ok(files) = &walked
                && !photos_done.load(Ordering::Relaxed)
            {
                with(app, |state| {
                    state.roll_seen(ticket, files.len(), None, Phase::ReadingPhotos)
                });
            }
            (walked, walking)
        },
        async {
            let known = photos(udid, ticket, &wanted, &mut copied).await;
            photos_done.store(true, Ordering::Relaxed);
            (known, started.elapsed())
        }
    );
    // Only opening a connection says the phone is locked: a question on one
    // that is open just fails. So a part that failed asks once more whether
    // it was a lock, and then the roll is read again once the phone opens,
    // with its dates, edits and all.
    let locked = || async { matches!(files_of(udid).await, Err(Need::Unlock)) };
    let mut media = match walked {
        Err(Need::Failed { .. }) if locked().await => return Err(Need::Unlock),
        walked => walked?,
    };

    // Keep counting what was found in /DCIM even after Photos rules files out.
    let seen = media.len();
    let (undated, favorites_available) = match &known {
        Ok((known, available)) => {
            settle(&mut media, known);
            (None, *available)
        }
        Err(Need::Unlock) => return Err(Need::Unlock),
        Err(_) if locked().await => return Err(Need::Unlock),
        Err(reason) => {
            crate::note(
                app,
                &format!("dating files by when they were written: {reason}"),
            );
            (Some(reason.to_string()), false)
        }
    };

    let known = known.as_ref().ok().map(|(files, _)| files);
    mark_live_videos(&mut media, known);

    // Edits and iCloud's originals are files of their own outside /DCIM.
    // Without them the import still stands, and a later one takes them; the
    // window says how many it missed, so it never calls the folder up to date.
    let mut missed = 0;
    if let Some(known) = known {
        let checking = || {
            with(app, |state| {
                state.roll_seen(ticket, seen, None, Phase::CheckingEdits)
            })
        };
        let (found, unread, why) = beside(udid, &media, known, &wanted, checking).await?;
        if unread > 0 && locked().await {
            return Err(Need::Unlock);
        }
        if let Some(reason) = why {
            crate::note(
                app,
                &format!("cannot read the edits or iCloud's originals: {reason}"),
            );
        }
        media.extend(found);
        missed = unread;
    }

    // How long each part took, so a slow reading can be told apart in a log,
    // and which files it found, so two readings of one phone can be compared.
    let identity = {
        let mut keys: Vec<_> = media
            .iter()
            .map(|file| (&file.path, file.size, file.mtime))
            .collect();
        keys.sort();
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&keys, &mut hasher);
        std::hash::Hasher::finish(&hasher)
    };
    crate::note(
        app,
        &format!(
            "read {} files ({identity:016x}): the walk {:.1}s, Photos.sqlite {} MB in {:.1}s and {} tries, all {:.1}s, {missed} edits or originals unreadable",
            media.len(),
            walking.as_secs_f64(),
            copied.bytes >> 20,
            dating.as_secs_f64(),
            copied.tries,
            started.elapsed().as_secs_f64(),
        ),
    );

    Ok(Walked {
        media,
        undated,
        missed,
        favorites_available,
    })
}

/// What `call` answers, or None when the file or folder is not on the phone.
/// Any other error is an error.
async fn if_there<T>(
    what: &str,
    call: impl Future<Output = Result<T, IdeviceError>>,
) -> Result<Option<T>, Fault> {
    match tokio::time::timeout(PATIENCE, call).await {
        Err(_) => Err(Fault::Silent(format!("{what}: no answer in time"))),
        Ok(Err(IdeviceError::Afc(AfcError::ObjectNotFound))) => Ok(None),
        Ok(answered) => answered
            .map(Some)
            .map_err(|e| Fault::Refused(format!("{what}: {e}"))),
    }
}

/// Photos' render of each edited file, and the originals iCloud keeps on the
/// phone, as far as they are there yet: Photos lists an edit before it is
/// rendered, and an original before its file has arrived. Also how many could
/// not be read, and why, when the phone stopped answering: what was found by
/// then stands, and the rest go unasked. Only a locked phone is an error.
async fn beside(
    udid: &str,
    media: &[Media],
    known: &HashMap<String, Known>,
    wanted: &(dyn Fn() -> bool + Sync),
    checking: impl FnOnce() -> bool,
) -> Result<(Vec<Media>, usize, Option<String>), Need> {
    let edited: Vec<&Media> = media
        .iter()
        .filter(|file| {
            matches!(
                known.get(&file.path),
                Some(Known::Taken { edited: true, .. })
            )
        })
        .collect();
    let kept: Vec<(&String, &Known)> = known
        .iter()
        .filter(|(_, known)| matches!(known, Known::Kept { .. }))
        .collect();
    // Those not yet answered.
    let mut left = edited.len() + kept.len();
    if left == 0 || !checking() {
        return Ok((Vec::new(), 0, None));
    }

    let mut afc = match files_of(udid).await {
        Ok(afc) => afc,
        Err(Need::Unlock) => return Err(Need::Unlock),
        Err(reason) => return Ok((Vec::new(), left, Some(reason.to_string()))),
    };
    let mut found = Vec::new();
    let mut skipped = 0;

    for original in edited {
        if !wanted() {
            return Ok((Vec::new(), 0, None));
        }
        match edits(&mut afc, original).await {
            Ok(edits) => found.extend(edits),
            Err(Fault::Refused(_)) => skipped += 1,
            // Every later question would wait as long.
            Err(Fault::Silent(reason)) => return Ok((found, skipped + left, Some(reason))),
        }
        left -= 1;
    }

    for (path, known) in kept {
        if !wanted() {
            return Ok((Vec::new(), 0, None));
        }
        let Known::Kept {
            taken,
            kind,
            name,
            hidden,
            favorite,
        } = known
        else {
            continue;
        };
        match if_there("cannot read an original", afc.get_file_info(path)).await {
            // Its path, size and mtime are what the folder knows it by.
            Ok(Some(info)) => found.push(Media {
                path: path.clone(),
                name: name.clone(),
                size: info.size as u64,
                mtime: info.modified,
                taken: taken.unwrap_or_else(|| here(info.modified)),
                kind: kind.unwrap_or(Kind::of(name)),
                hidden: *hidden,
                favorite: *favorite,
            }),
            Ok(None) => {}
            Err(Fault::Refused(_)) => skipped += 1,
            Err(Fault::Silent(reason)) => return Ok((found, skipped + left, Some(reason))),
        }
        left -= 1;
    }

    Ok((found, skipped, None))
}

/// Photos' render of one edited file: FullSizeRender.jpg, .heic or .mov,
/// beside the recipe of the edit. It is dated and sorted with its original;
/// the clip of an edited Live Photo is that Live Photo's clip.
async fn edits(afc: &mut AfcClient, original: &Media) -> Result<Vec<Media>, Fault> {
    let Some((folder, name)) = original.path.rsplit_once('/') else {
        return Ok(Vec::new());
    };
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let adjustments = format!("{MUTATIONS}{folder}/{stem}/Adjustments");

    let Some(names) = if_there("cannot read an edit", afc.list_dir(&adjustments)).await? else {
        return Ok(Vec::new());
    };

    let mut found = Vec::new();
    for name in names
        .iter()
        .filter(|name| name.starts_with("FullSizeRender."))
    {
        let path = format!("{adjustments}/{name}");
        let Some(info) = if_there("cannot read an edit", afc.get_file_info(&path)).await? else {
            continue;
        };
        let kind = match (original.kind, Kind::of(&path)) {
            (Kind::LivePhoto, Kind::Video) => Kind::LiveVideo,
            (kind, _) => kind,
        };

        found.push(Media {
            name: edited_name(&original.name, &path),
            path,
            size: info.size as u64,
            mtime: info.modified,
            taken: original.taken,
            kind,
            // An edit is where its photo is.
            hidden: original.hidden,
            favorite: original.favorite,
        });
    }

    Ok(found)
}

/// How many connections ask the phone about its files at once while the
/// camera roll is read. Photos.sqlite comes in alongside, and two are enough
/// for the walk to end before it does; more only open connections.
const READERS: usize = 2;

/// The camera roll's files and folders, as `walk_dcim` shares them out: each
/// reader takes the next file not yet asked about.
struct Reading {
    paths: Vec<String>,
    cursor: AtomicUsize,
    /// Files asked about so far, by all readers: what the window counts.
    found: AtomicUsize,
    stop: AtomicBool,
}

/// Every photo and video in /DCIM, in the order the folders list them. The
/// names come from one connection; asking for each file's size and date is
/// a round trip per file, shared out over `READERS` connections.
async fn walk_dcim(app: &AppHandle, udid: &str, ticket: u64) -> Result<Vec<Media>, Need> {
    let mut afc = files_of(udid).await?;
    let reading = Arc::new(Reading {
        paths: list_dcim(&mut afc).await?,
        cursor: AtomicUsize::new(0),
        found: AtomicUsize::new(0),
        stop: AtomicBool::new(false),
    });

    let mut pool = JoinSet::new();
    let mut first = Some(afc);
    for _ in 0..READERS {
        let afc = first.take();
        let (reading, app, udid) = (reading.clone(), app.clone(), udid.to_string());
        pool.spawn(async move { read_files(afc, &reading, &app, &udid, ticket).await });
    }

    let mut media = Vec::new();
    let mut failed = None;
    while let Some(done) = pool.join_next().await {
        let read = done.unwrap_or_else(|panic| {
            Err(format!("a reader of the camera roll stopped unexpectedly: {panic}").into())
        });
        match read {
            Ok(found) => media.extend(found),
            Err(reason) => {
                // One file unread is a camera roll that cannot be trusted.
                reading.stop.store(true, Ordering::Relaxed);
                failed.get_or_insert(reason);
            }
        }
    }
    if let Some(reason) = failed {
        return Err(reason);
    }

    media.sort_by_key(|(index, _)| *index);
    Ok(media.into_iter().map(|(_, file)| file).collect())
}

/// The path of every photo and video under /DCIM, as its folders list them.
async fn list_dcim(afc: &mut AfcClient) -> Result<Vec<String>, String> {
    let mut pending = vec!["/DCIM".to_string()];
    let mut paths = Vec::new();

    while let Some(directory) = pending.pop() {
        // Every folder under /DCIM has to be readable. Calling a listing
        // that failed "an entry that turned out to be a file" would hand back
        // a camera roll with a whole 10xAPPLE missing and nothing said.
        let names = within("cannot read the camera roll", afc.list_dir(&directory)).await?;

        for name in names {
            if name == "." || name == ".." {
                continue;
            }

            let path = format!("{directory}/{name}");

            // /DCIM holds folders like 100APPLE and files like IMG_0001.HEIC,
            // so the extension settles it for every file without a round trip
            // per entry. What has no extension is asked about — a dozen names
            // in a camera roll, and the alternative is guessing.
            let Some((_, extension)) = name.rsplit_once('.') else {
                let info = within("cannot read the camera roll", afc.get_file_info(&path)).await?;

                if info.st_ifmt == "S_IFDIR" {
                    pending.push(path)
                }

                continue;
            };

            if MEDIA.contains(&extension.to_lowercase().as_str()) {
                paths.push(path);
            }
        }
    }

    Ok(paths)
}

/// One reader's share of the camera roll: each file it took, with where it
/// is in the list. A reader that cannot open a connection of its own leaves
/// its share to the others; the first is handed the one that listed.
async fn read_files(
    afc: Option<AfcClient>,
    reading: &Reading,
    app: &AppHandle,
    udid: &str,
    ticket: u64,
) -> Result<Vec<(usize, Media)>, Need> {
    let mut afc = match afc {
        Some(afc) => afc,
        None => match files_of(udid).await {
            Ok(afc) => afc,
            Err(_) => return Ok(Vec::new()),
        },
    };

    let mut found = Vec::new();
    // A still, never a video: which .MOV is a Live Photo's clip, with no
    // thumbnail of its own, is only known once the walk ends.
    let mut latest = None;

    while !reading.stop.load(Ordering::Relaxed) {
        let index = reading.cursor.fetch_add(1, Ordering::Relaxed);
        let Some(path) = reading.paths.get(index) else {
            break;
        };

        let info = within("cannot read the camera roll", afc.get_file_info(path)).await?;
        let name = path
            .rsplit_once('/')
            .map_or(path.as_str(), |(_, name)| name);

        let file = Media {
            kind: Kind::of(path),
            name: name.to_string(),
            path: path.clone(),
            size: info.size as u64,
            mtime: info.modified,
            taken: here(info.modified),
            // Only Photos' record says; `settle` reads it.
            hidden: false,
            favorite: false,
        };

        if file.kind != Kind::Video {
            latest = Some(file.path.clone());
        }

        found.push((index, file));

        // Nobody waits for this walk any more: another phone was chosen,
        // or somebody looked again. Every question it asks slows the walk
        // that replaced it.
        let seen = reading.found.fetch_add(1, Ordering::Relaxed) + 1;
        if seen.is_multiple_of(100)
            && !with(app, |state| {
                state.roll_seen(ticket, seen, latest.clone(), Phase::Counting)
            })
        {
            return Err("nobody is waiting for this walk".to_string().into());
        }
    }

    Ok(found)
}

/// What the Photos app knows about one file in /DCIM.
#[derive(Debug, PartialEq)]
pub enum Known {
    Taken {
        taken: Option<chrono::DateTime<chrono::FixedOffset>>,
        /// What it is, when Photos says more than the file's name does.
        kind: Option<Kind>,
        /// Edited in Photos: its render sits under /PhotoData/Mutations.
        edited: bool,
        /// In the Hidden album: shown there, and nowhere else in Photos.
        hidden: bool,
        favorite: bool,
    },
    /// An original iCloud Photos keeps on the phone outside /DCIM: taken on
    /// another device, or shared to this one. Photos names its file by an
    /// id, so it carries the name it had where it was taken.
    Kept {
        taken: Option<chrono::DateTime<chrono::FixedOffset>>,
        kind: Option<Kind>,
        name: String,
        /// In the Hidden album.
        hidden: bool,
        favorite: bool,
    },
    /// Photos does not show it: it is in Recently Deleted, where it stays in
    /// /DCIM for 30 days, or it is a frame of a burst that was not picked.
    /// Not the Hidden album: a photo there is kept, and says so above.
    Unshown,
}

/// Core Data counts seconds from 2001-01-01 UTC.
const APPLE_EPOCH: i64 = 978_307_200;

/// How the copy of Photos' record went, for the log: its size, and how many
/// tries it took.
#[derive(Default)]
struct Pulled {
    bytes: u64,
    tries: u32,
}

/// How long Photos may keep changing before its record is read without:
/// the files are then dated by when they were written.
const BUSY: Duration = Duration::from_secs(60);

/// What Photos knows about each file by its path on the phone, and whether
/// it identified favorites.
async fn photos(
    udid: &str,
    ticket: u64,
    wanted: &(dyn Fn() -> bool + Sync),
    copied: &mut Pulled,
) -> Result<(HashMap<String, Known>, bool), Need> {
    let scratch =
        std::env::temp_dir().join(format!("rollport-photos-{}-{ticket}", std::process::id()));

    sweep_photos();

    let read = async {
        fs::create_dir_all(&scratch).doing("cannot make a scratch folder")?;
        let mut afc = files_of(udid).await?;

        let (db, wal) = (
            scratch.join("Photos.sqlite"),
            scratch.join("Photos.sqlite-wal"),
        );

        // Photos writes while we copy: a database and -wal from two moments
        // read as damaged, or worse, as rows that never stood together. So the
        // copy counts only when neither file changed on the phone meanwhile.
        // Photos writes the -wal often and the database only when it folds
        // the -wal in, so a database that did not change is kept, and only
        // its -wal is fetched again.
        //
        // Photos can write for a while, such as while iCloud brings photos
        // down after an unlock. It is busy, not broken, so it is asked again
        // after a pause for as long as BUSY allows.
        let mut kept = None;
        let mut why = "Photos kept changing while it was copied".to_string();
        let started = Instant::now();
        loop {
            if copied.tries > 0 {
                if started.elapsed() > BUSY || !wanted() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            copied.tries += 1;
            let before = moments(&mut afc).await;

            if kept != Some(before[0]) {
                pull(&mut afc, PHOTOS_DB, &db, wanted)
                    .await
                    .doing("Photos.sqlite")?;
                copied.bytes = before[0].map_or(0, |(size, _)| size as u64);
            }

            // Recent changes sit in the -wal file until Photos folds them in,
            // and SQLite replays it on open. Not the -shm: it is an index of
            // the -wal in shared memory, and SQLite rebuilds it.
            let _ = fs::remove_file(&wal);
            if let Err(reason) = pull(&mut afc, PHOTOS_WAL, &wal, wanted).await {
                let _ = fs::remove_file(&wal);
                // Only a -wal that is not there is no -wal. One that broke
                // off holds what the database alone does not, such as a
                // photo hidden a minute ago.
                // It may have broken off because Photos folded it in: the
                // next try asks again.
                if if_there("Photos.sqlite-wal", afc.get_file_info(PHOTOS_WAL))
                    .await?
                    .is_some()
                {
                    why = format!("Photos.sqlite-wal: {reason}");
                    kept = Some(before[0]);
                    continue;
                }
            }

            let after = moments(&mut afc).await;
            if after == before {
                return Ok(read_photos(&db).doing("cannot read Photos.sqlite")?);
            }
            kept = (after[0] == before[0]).then_some(before[0]);
        }

        Err(why.into())
    }
    .await;

    let _ = fs::remove_dir_all(&scratch);

    read
}

/// A copy of Photos.sqlite left behind by a run that was killed: hundreds of
/// megabytes in a folder nobody looks in. One another window is making
/// changes every second; one this old belongs to nobody.
fn sweep_photos() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };

    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("rollport-photos-")
        {
            continue;
        }

        let old = |meta: std::io::Result<fs::Metadata>| {
            meta.and_then(|meta| meta.modified())
                .is_ok_and(|when| when.elapsed().is_ok_and(|age| age > ABANDONED))
        };

        // The folder too: one just made is empty until its copy begins.
        let abandoned = old(entry.metadata())
            && fs::read_dir(entry.path())
                .is_ok_and(|files| files.flatten().all(|file| old(file.metadata())));

        if abandoned {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

const PHOTOS_DB: &str = "/PhotoData/Photos.sqlite";
const PHOTOS_WAL: &str = "/PhotoData/Photos.sqlite-wal";

/// The size and change time of the database and its -wal, as far as AFC says.
async fn moments(afc: &mut AfcClient) -> [Option<(usize, chrono::NaiveDateTime)>; 2] {
    let mut seen = [None, None];
    for (slot, path) in seen.iter_mut().zip([PHOTOS_DB, PHOTOS_WAL]) {
        *slot = tokio::time::timeout(PATIENCE, afc.get_file_info(path))
            .await
            .ok()
            .and_then(Result::ok)
            .map(|info| (info.size, info.modified));
    }
    seen
}

/// One file from the phone to the disk, whole.
/// Stops early, closing what it opened, once it is no longer `wanted`.
async fn pull(
    afc: &mut AfcClient,
    from: &str,
    to: &Path,
    wanted: &(dyn Fn() -> bool + Sync),
) -> Result<(), String> {
    let mut file = within("cannot open it", afc.open(from, AfcFopenMode::RdOnly)).await?;

    let read = async {
        let mut sink = tokio::fs::File::create(to).await.doing("cannot write it")?;
        for chunk in 0usize.. {
            if chunk % 16 == 0 && !wanted() {
                return Err("nobody is waiting for it".to_string());
            }
            let bytes = within("cannot read it", file.read_n(CHUNK)).await?;
            if bytes.is_empty() {
                break;
            }
            sink.write_all(&bytes).await.doing("cannot write it")?;
        }
        sink.flush().await.doing("cannot write it")
    }
    .await;

    // idevice asserts when an open file is dropped without being closed.
    within("cannot close it", file.close()).await?;

    read
}

/// Photos.sqlite holds a row per photo or film, under the folder and name it
/// has in /DCIM; a Live Photo's clip has none of its own. ZDATECREATED is
/// the time Photos shows, and moves when somebody adjusts it there. Each file
/// matches one row by this path; a .MOV with no row is the clip beside its
/// Live Photo's still. Also whether Photos can tell us which are favorites.
pub fn read_photos(path: &Path) -> rusqlite::Result<(HashMap<String, Known>, bool)> {
    // Read-only: the copy is thrown away, and SQLite would otherwise fold the
    // -wal into it as it closes.
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;

    // Columns come and go between versions of iOS, and the asset table was
    // ZGENERICASSET before iOS 14. A column this iOS lacks reads as empty, so
    // an older phone still gets what its database has.
    let columns = |table: &str| -> rusqlite::Result<HashSet<String>> {
        db.prepare(&format!("PRAGMA table_info({table})"))?
            .query_map([], |row| row.get(1))?
            .collect()
    };
    let mut table = "ZASSET";
    let mut asset = columns(table)?;
    if asset.is_empty() {
        table = "ZGENERICASSET";
        asset = columns(table)?;
    }
    // Except which photos are hidden: read as empty, every hidden photo would
    // be imported into a folder that leaves the Hidden album on the iPhone.
    // Unread, Photos says nothing, and the window asks before importing.
    if !asset.contains("ZHIDDEN") {
        return Err(rusqlite::Error::InvalidColumnName(format!(
            "{table}.ZHIDDEN"
        )));
    }
    let extra = columns("ZADDITIONALASSETATTRIBUTES")?;
    let joined = extra.contains("ZASSET");

    let a = |name: &str| {
        if asset.contains(name) {
            format!("a.{name}")
        } else {
            "NULL".to_string()
        }
    };
    let x = |name: &str| {
        if joined && extra.contains(name) {
            format!("x.{name}")
        } else {
            "NULL".to_string()
        }
    };
    let join = if joined {
        "LEFT JOIN ZADDITIONALASSETATTRIBUTES x ON x.ZASSET = a.Z_PK"
    } else {
        ""
    };

    let (created, trashed, zone) = (a("ZDATECREATED"), a("ZTRASHEDSTATE"), x("ZTIMEZONEOFFSET"));
    let (burst, visibility, kind) = (
        a("ZAVALANCHEUUID"),
        a("ZVISIBILITYSTATE"),
        a("ZKINDSUBTYPE"),
    );
    let (adjusted, has_adjustments) = (a("ZADJUSTMENTSSTATE"), a("ZHASADJUSTMENTS"));
    let (original, cloud) = (x("ZORIGINALFILENAME"), a("ZCLOUDLOCALSTATE"));
    let in_hidden = a("ZHIDDEN");
    let favorite = a("ZFAVORITE");
    let mut favorites_available = asset.contains("ZFAVORITE");

    let mut rows = db.prepare(&format!(
        "SELECT a.ZDIRECTORY, a.ZFILENAME, {created}, {trashed}, {zone},
                {burst} IS NOT NULL AND {visibility} != 0, {kind},
                COALESCE({adjusted}, 0) > 0 OR COALESCE({has_adjustments}, 0) = 1, {original},
                COALESCE({in_hidden}, 0) != 0, {favorite}
         FROM {table} a {join}
         WHERE (a.ZDIRECTORY LIKE 'DCIM/%'
                OR ({cloud} = 1 AND (a.ZDIRECTORY LIKE 'PhotoData/CPLAssets%'
                                     OR a.ZDIRECTORY LIKE 'CPLAssets%')))
           AND a.ZFILENAME IS NOT NULL"
    ))?;

    let files = rows.query_map([], |row| {
        let folder: String = row.get(0)?;
        let file: String = row.get(1)?;
        // iCloud's store sits under /PhotoData, which some versions leave out.
        let folder = match folder.starts_with("CPLAssets") {
            true => format!("PhotoData/{folder}"),
            false => folder,
        };
        let path = format!("/{folder}/{file}");
        let created: Option<f64> = row.get(2)?;
        let trashed: Option<i64> = row.get(3)?;
        let offset: Option<i64> = row.get(4)?;
        // A burst keeps every frame in /DCIM, and Photos shows the picked
        // ones: 0 is shown, 2 is not (as osxphotos reads it).
        let unpicked: Option<bool> = row.get(5)?;
        let kind = match row.get::<_, Option<i64>>(6)? {
            Some(2) => Some(Kind::LivePhoto),
            Some(10) => Some(Kind::Screenshot),
            Some(103) => Some(Kind::ScreenRecording),
            _ => None,
        };
        let edited: Option<bool> = row.get(7)?;
        let original: Option<String> = row.get(8)?;
        let hidden: bool = row.get(9)?;

        if trashed.unwrap_or(0) != 0 || unpicked.unwrap_or(false) {
            return Ok((path, Known::Unshown));
        }

        // An unfamiliar value makes the filter unreliable. The other
        // columns still tell us which files are hidden and when to date them.
        let favorite = match row.get::<_, Option<i64>>(10) {
            Ok(Some(1)) => true,
            Ok(Some(0) | None) => false,
            _ => {
                favorites_available = false;
                false
            }
        };

        let taken = created
            .filter(|seconds| seconds.is_finite())
            .and_then(|seconds| (seconds.floor() as i64).checked_add(APPLE_EPOCH))
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
            .and_then(|seconds| {
                let zone = offset
                    .and_then(|offset| i32::try_from(offset).ok())
                    .and_then(chrono::FixedOffset::east_opt);
                match zone {
                    Some(zone) => seconds
                        .naive_utc()
                        .checked_add_offset(zone)
                        .map(|_| seconds.with_timezone(&zone)),
                    None => Some(here(seconds.naive_utc())),
                }
            });

        if !path.starts_with("/DCIM/") {
            // The name it had where it came from, as far as a folder can
            // hold it; Photos' own name for the file when none of it can.
            let name = original
                .map(|name| portable(&name))
                .filter(|name| !name.is_empty())
                .unwrap_or(file);
            return Ok((
                path,
                Known::Kept {
                    taken,
                    kind,
                    name,
                    hidden,
                    favorite,
                },
            ));
        }

        let edited = edited.unwrap_or(false);
        Ok((
            path,
            Known::Taken {
                taken,
                kind,
                edited,
                hidden,
                favorite,
            },
        ))
    })?;
    let files = files.collect::<rusqlite::Result<_>>()?;
    Ok((files, favorites_available))
}

/// Each file gets the time Photos shows for it, and what is in Recently
/// Deleted goes, with its Live Photo clip, which has no row of its own.
///
/// So does a photo the phone has not finished. Seconds after a shot, /DCIM
/// can hold IMG_2917D.HEIC beside IMG_2917.MOV while Photos' row already
/// names IMG_2917.HEIC, the photo it will become; the clip only pairs with
/// that. Both stay on the phone until the photo is finished, and the next
/// import takes the pair.
pub fn settle(media: &mut Vec<Media>, known: &HashMap<String, Known>) {
    let mut held: HashSet<String> = known
        .iter()
        .filter(|(_, known)| **known == Known::Unshown)
        .map(|(path, _)| stem(path))
        .collect();

    let named: HashSet<String> = known.keys().map(|path| stem(path)).collect();
    for file in media.iter().filter(|file| !known.contains_key(&file.path)) {
        if let Some(finished) = stem(&file.path).strip_suffix('d')
            && named.contains(finished)
        {
            held.insert(finished.to_string());
            held.insert(stem(&file.path));
        }
    }

    media.retain(|file| !held.contains(&stem(&file.path)));

    // A Live Photo's clip has no row of its own, and is hidden with its
    // still: by the name they share, as it is paired everywhere else.
    let hidden: HashSet<String> = known
        .iter()
        .filter(|(_, known)| matches!(known, Known::Taken { hidden: true, .. }))
        .map(|(path, _)| stem(path))
        .collect();

    for file in media.iter_mut() {
        match known.get(&file.path) {
            Some(Known::Taken {
                taken,
                kind,
                hidden,
                favorite,
                ..
            }) => {
                file.taken = taken.unwrap_or(file.taken);
                file.kind = kind.unwrap_or(file.kind);
                file.hidden = *hidden;
                file.favorite = *favorite;
            }
            _ => file.hidden = hidden.contains(&stem(&file.path)),
        }
    }
}

/// A .mov beside an image of the same name is the video half of a Live Photo,
/// and carries the image's time and favorite flag. The image is a Live Photo,
/// also where Photos does not say so, as on older iOS.
pub fn mark_live_videos(media: &mut [Media], known: Option<&HashMap<String, Known>>) {
    let still = |file: &Media| {
        matches!(
            extension(&file.path).as_deref(),
            Some("heic" | "heif" | "jpg" | "jpeg" | "dng")
        )
    };
    let movie = |file: &Media| extension(&file.path).as_deref() == Some("mov");

    let images: HashMap<_, _> = media
        .iter()
        .filter(|file| still(file))
        .map(|file| (stem(&file.path), (file.taken, file.favorite)))
        .collect();
    let clips: HashSet<String> = media
        .iter()
        .filter(|file| movie(file) && images.contains_key(&stem(&file.path)))
        .map(|file| stem(&file.path))
        .collect();

    for file in media.iter_mut() {
        if !clips.contains(&stem(&file.path)) {
            continue;
        }
        if movie(file) {
            file.kind = Kind::LiveVideo;
            let (taken, favorite) = images[&stem(&file.path)];
            file.taken = taken;
            // A movie with its own Photos row has its own favorite flag.
            if known.is_some_and(|files| !files.contains_key(&file.path)) {
                file.favorite = favorite;
            }
        } else if still(file) && file.kind == Kind::Photo {
            file.kind = Kind::LivePhoto;
        }
    }
}

pub const CHUNK: usize = 1 << 20;

/// How often the window hears about progress.
const ANNOUNCE: Duration = Duration::from_millis(200);

/// How long it takes a change in speed to be most of what the rate says. A
/// long import should not be judged by how its first file went, and a phone
/// that slows down halfway should be believed within a few seconds.
const SETTLE: f64 = 8.0;

/// No time left is quoted before the rate has this many seconds behind it.
const WARM_UP: f64 = 3.0;

/// A quoted time left counts down with the clock, and is replaced only when it
/// has stood this long and the fresh estimate is this far from it. Quoted
/// again on every announcement, it would change several times a second.
const REQUOTE: f64 = 5.0;
const DRIFT: f64 = 0.1;

/// The time left to show, as (seconds left, quoted at), in seconds since the
/// run began: the standing quote, or a new one from `fresh` when there is
/// none yet or the standing one has drifted.
fn requote(quote: Option<(f64, f64)>, fresh: Option<f64>, now: f64) -> Option<(f64, f64)> {
    let Some(fresh) = fresh.filter(|_| now >= WARM_UP) else {
        return quote;
    };

    match quote {
        Some((left, at)) => {
            let shown = (left - (now - at)).max(0.0);
            let drifted = (fresh - shown).abs() > DRIFT * shown.max(1.0);

            if now - at >= REQUOTE && drifted {
                Some((fresh, now))
            } else {
                quote
            }
        }
        None => Some((fresh, now)),
    }
}

/// The time left, from bytes as they stream rather than as files finish: the
/// workers finishing a big video in one sample would read as a burst of speed.
#[derive(Default)]
struct TimeLeft {
    /// Bytes a second, discounting the past.
    rate: f64,
    /// The last sample, in seconds since the run began, and the bytes then.
    sampled: (f64, u64),
    quote: Option<(f64, f64)>,
}

impl TimeLeft {
    /// Seconds left at `now`, in seconds since the run began, with `arrived`
    /// bytes streamed so far and `left` still to fetch.
    fn at(&mut self, now: f64, arrived: u64, left: u64) -> Option<u64> {
        // Weighted by how long the sample took, so the smoothing does not
        // change meaning when the announcements bunch up or spread out.
        let (then, before) = self.sampled;
        let over = now - then;

        if over > 0.0 {
            let just_now = arrived.saturating_sub(before) as f64 / over;
            let weight = 1.0 - (-over / SETTLE).exp();

            self.rate = if self.rate == 0.0 {
                just_now
            } else {
                self.rate + (just_now - self.rate) * weight
            };
            self.sampled = (now, arrived);
        }

        let fresh = (self.rate > 1.0).then(|| left as f64 / self.rate);
        self.quote = requote(self.quote, fresh, now);
        self.quote
            .map(|(left, at)| (left - (now - at)).max(0.0) as u64)
    }
}

/// Apple's name for an edited copy: IMG_E2739.JPG for IMG_2739.PNG's render
/// in JPEG.
pub fn edited_name(original: &str, render: &str) -> String {
    let stem = original.rsplit_once('.').map_or(original, |(stem, _)| stem);
    let extension = extension(render).unwrap_or_default().to_uppercase();
    match stem.split_once('_') {
        Some((prefix, number)) => format!("{prefix}_E{number}.{extension}"),
        None => format!("{stem}_E.{extension}"),
    }
}

/// Connections at once. When the files are small most of the time goes on
/// waiting for the phone to answer rather than on reading, so the fetches
/// overlap; the CLI asked this many of real hardware.
const WORKERS: usize = 4;

/// A file that fails gets more goes, a moment apart. A wobble on one file
/// is not a reason to leave it for the next run, and a long run should not
/// stall on one that will never arrive.
const ATTEMPTS: u32 = 3;
const BACKOFF: Duration = Duration::from_millis(250);

/// What every worker of one run shares.
pub struct Job {
    udid: String,
    destination: PathBuf,
    layout: String,
    files: Vec<Media>,
    /// The next file no worker has taken yet.
    cursor: AtomicUsize,
    cancel: Arc<AtomicBool>,
    /// Bytes read from the phone so far, also of files that then failed.
    streamed: AtomicU64,
    /// What the files being copied right now have still to write: the disk
    /// does not yet show it.
    held: Mutex<u64>,
    /// The disk refused a file for its size: FAT32 holds none over 4 GB, so
    /// a later one that large stays on the phone without being fetched.
    too_large: AtomicBool,
    /// Each photo with more than one file, by `Media::owner`: a Live
    /// Photo's still and clip, a photo and its edits. One lock for all of
    /// them: two photos that want the same names would otherwise each take
    /// half of them.
    photos: Mutex<HashMap<String, Photo>>,
}

/// The files of one photo in a run, and the suffix they are named with once
/// one of them has a name: other apps take a still and its clip for a pair
/// only while their names match.
struct Photo {
    /// Where they are in `Job::files`.
    files: Vec<usize>,
    suffix: Option<usize>,
}

impl Job {
    fn new(
        udid: &str,
        destination: &Path,
        layout: &str,
        files: Vec<Media>,
        cancel: Arc<AtomicBool>,
    ) -> Job {
        let mut photos: HashMap<String, Photo> = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            photos
                .entry(file.owner())
                .or_insert(Photo {
                    files: Vec::new(),
                    suffix: None,
                })
                .files
                .push(index);
        }
        photos.retain(|_, photo| photo.files.len() > 1);

        Job {
            udid: udid.to_string(),
            destination: destination.to_path_buf(),
            layout: layout.to_string(),
            files,
            cursor: AtomicUsize::new(0),
            cancel,
            streamed: AtomicU64::new(0),
            held: Mutex::new(0),
            too_large: AtomicBool::new(false),
            photos: Mutex::new(photos),
        }
    }

    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// A name for this file that nothing else has taken, as `claim` finds
    /// one, with the suffix of the other files of its photo. The first of
    /// them to get a name takes the first suffix free for them all.
    fn claim(&self, file: &Media, target: PathBuf) -> Result<PathBuf, Failed> {
        let mut photos = self.photos.lock().unwrap_or_else(|e| e.into_inner());
        let Some(photo) = photos.get_mut(&file.owner()) else {
            drop(photos);
            return claim(target);
        };

        if let Some(n) = photo.suffix {
            // Something outside this run took it since: the file lands apart
            // from its pair rather than not at all.
            return match take(suffixed(&target, n))? {
                Some(name) => Ok(name),
                None => claim(target),
            };
        }

        let others: Vec<(PathBuf, &Media)> = photo
            .files
            .iter()
            .map(|&index| &self.files[index])
            .filter(|other| other.path != file.path)
            .map(|other| {
                let rendered = render(&self.layout, &other.name, other.taken.naive_local());
                (self.destination.join(rendered), other)
            })
            .collect();

        for n in 0.. {
            // A partner from an earlier run, already on disk, is no obstacle.
            let free = others.iter().all(|(name, other)| {
                let name = suffixed(name, n);
                !name.exists() || may_hold(&name, other)
            });
            if free && let Some(name) = take(suffixed(&target, n))? {
                photo.suffix = Some(n);
                return Ok(name);
            }
        }

        unreachable!()
    }
}

/// Copy these files into the folder. An Err is a run that never began: the
/// phone would not open its files, or the folder would not open.
pub async fn copy_all(
    app: &AppHandle,
    udid: &str,
    destination: &Path,
    media: Vec<Media>,
    settings: Settings,
    cancel: &Arc<AtomicBool>,
) -> Result<Report, Need> {
    // That the phone will talk to us at all, established once, before the
    // workers each decide it for themselves, and before rollport-library.db is made: a
    // first run that cannot reach the phone writes nothing into the folder.
    let mut first = Some(files_of(udid).await?);

    // Opening rollport-library.db is blocking work, kept off the async workers.
    let opened = tokio::task::spawn_blocking({
        let destination = destination.to_path_buf();

        move || {
            // Before anything is written: another import into this folder, from
            // another window, user or computer, would fetch the same photos.
            let Some(lock) = lock_folder(&destination)? else {
                return Ok(None);
            };

            // The one moment a rollport-library.db is brought into being, if it is not
            // there yet. Until now the folder was somewhere you had chosen,
            // not something we had written to. Files are named and taken as
            // it then says: one that has imported keeps its own, and another
            // window may have changed what it takes since this one read it.
            let library = Library::create(&destination)?;
            library.seed_settings(&settings)?;

            sweep(&destination);

            let saved = library.settings()?;

            Ok::<_, String>(Some((library, saved, lock)))
        }
    })
    .await
    .doing("cannot read rollport-library.db")?;

    // Claim until the copy returns, and let go by the system if the app dies.
    // None: another import holds the folder, and this one waits for it.
    let Some((library, saved, _lock)) = opened? else {
        return Ok(Report::ended(udid, End::Busy));
    };
    let media = media
        .into_iter()
        .filter(|file| saved.takes.takes(file))
        .collect();
    let job = Arc::new(Job::new(
        udid,
        destination,
        &saved.layout,
        media,
        cancel.clone(),
    ));
    let mut tally = Tally::new(&job.files);
    let started = Instant::now();
    let mut time_left = TimeLeft::default();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut pool = tokio::task::JoinSet::new();

    for _ in 0..WORKERS {
        // The first worker inherits the connection that has already proved
        // itself. The rest open their own, and one that cannot open one leaves
        // its share of the queue to the others.
        let mut afc = first.take();
        let (job, tx) = (job.clone(), tx.clone());

        pool.spawn(async move {
            while !job.stopped() {
                let index = job.cursor.fetch_add(1, Ordering::Relaxed);
                let Some(file) = job.files.get(index) else {
                    break;
                };
                let outcome = fetch(&mut afc, file, &job).await;
                if tx.send((index, outcome)).is_err() {
                    break;
                }
            }
        });
    }

    // Every worker holds a clone; this one would keep the loop below waiting
    // for a sender that never sends.
    drop(tx);

    // Said on a clock, not as files finish: one big video can take minutes.
    let mut tick = tokio::time::interval(ANNOUNCE);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let finished = tokio::select! {
            finished = rx.recv() => match finished {
                Some(finished) => Some(finished),
                None => break,
            },
            _ = tick.tick() => None,
        };

        if let Some((index, outcome)) = finished {
            let file = &job.files[index];

            if let Ok(Copied::Undated(reason)) = &outcome {
                crate::note(app, &format!("cannot date {}: {reason}", file.name));
            }

            if tally.land(file, outcome, job.stopped(), |file| library.record(file)) {
                job.cancel.store(true, Ordering::Relaxed);
            }

            // The last announcement waits for no clock.
            if !tally.files_left.is_empty() {
                continue;
            }
        }

        let arrived = job.streamed.load(Ordering::Relaxed);
        let eta = time_left.at(
            started.elapsed().as_secs_f64(),
            arrived,
            tally.left(arrived),
        );
        crate::progressed(app, tally.progress(arrived, eta));
    }

    // A worker that panicked never reported its file. It is one that did not
    // arrive, not one that was never there.
    while let Some(joined) = pool.join_next().await {
        // After Stop, that is idevice's debug assert on a phone that went
        // away mid-close (see `Tally::lose`).
        if joined.is_err() {
            tally.crashed(job.stopped());
        }
    }

    Ok(tally.report(udid, started.elapsed().as_secs(), job.stopped()))
}

/// One file, with more goes when it failed by itself. After a failure the
/// connection is dropped: it may have been the connection rather than the
/// file, and a dead one would fail the next goes just as fast.
async fn fetch(afc: &mut Option<AfcClient>, file: &Media, job: &Job) -> Result<Copied, Failed> {
    let mut outcome = Err(Failed::Stopped);

    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(BACKOFF).await;
        }
        if job.stopped() {
            return Err(Failed::Stopped);
        }

        let client = match afc {
            Some(client) => client,
            None => match files_of(&job.udid).await {
                Ok(open) => afc.insert(open),
                Err(reason) => {
                    outcome = Err(Failed::File(reason.to_string()));
                    continue;
                }
            },
        };

        outcome = copy(client, file, job).await;

        if matches!(outcome, Err(Failed::TooLarge)) {
            job.too_large.store(true, Ordering::Relaxed);
        }
        if !worth_again(&outcome) {
            return outcome;
        }
        *afc = None;
    }

    outcome
}

/// What a run has done, counted as each file's outcome lands.
struct Tally<'a> {
    /// Photos and videos as `Batch::items` counts them.
    items: usize,
    /// How many files of each of them have still to report, by
    /// `Media::owner`. One is done once it is gone from here, and the run
    /// once this is empty.
    files_left: HashMap<String, usize>,
    total_bytes: u64,
    /// What the files done weigh, whatever became of them.
    bytes: u64,
    /// The newest photo that landed, for the window's prints.
    latest: Option<Print>,
    landed: Vec<&'a Media>,
    /// The files that did not arrive, by name, with what each said. Which
    /// file, and what it said, is the difference between one bad photo and a
    /// phone that locked halfway through.
    lost: Vec<(String, String)>,
    full: bool,
    /// Why the run is over before its end, once the folder has said. The
    /// workers are stopped by the flag, between chunks, and drained: aborting
    /// one mid-read drops an AFC file unclosed, which idevice asserts against.
    fatal: Option<String>,
}

impl<'a> Tally<'a> {
    fn new(files: &'a [Media]) -> Tally<'a> {
        let mut files_left: HashMap<String, usize> = HashMap::new();
        for file in files {
            *files_left.entry(file.owner()).or_default() += 1;
        }
        Tally {
            items: files_left.len(),
            files_left,
            total_bytes: files.iter().map(|file| file.size).sum(),
            bytes: 0,
            latest: None,
            landed: Vec::new(),
            lost: Vec::new(),
            full: false,
            fatal: None,
        }
    }

    /// One file's outcome, `stopped` when the run was told to stop. What
    /// landed is recorded in the folder. Answers whether the run ends: a
    /// folder that cannot be written to fails every file left the same way.
    fn land(
        &mut self,
        file: &'a Media,
        outcome: Result<Copied, Failed>,
        stopped: bool,
        record: impl FnOnce(&Media) -> Result<(), String>,
    ) -> bool {
        let ends = match self.counted(file, outcome, stopped) {
            Ok(true) => record(file).err(),
            Ok(false) => None,
            Err(reason) => Some(reason),
        };
        let Some(reason) = ends else {
            return false;
        };
        self.fatal.get_or_insert(reason);
        true
    }

    /// A worker panicked before it said which file.
    fn crashed(&mut self, stopped: bool) {
        self.lose("", "the copy stopped unexpectedly".into(), stopped);
    }

    /// One file that did not arrive. After Stop it is not lost: the stop
    /// broke it off, the phone still has all of it, and the folder takes it
    /// next time. Nor after a broken folder, which raises the stop flag too
    /// and is said once, as the run's end.
    fn lose(&mut self, name: &str, reason: String, stopped: bool) {
        if !stopped {
            self.lost.push((name.to_string(), reason));
        }
    }

    /// Counts one file's outcome. Answers whether to record the file, or
    /// why the run ends.
    fn counted(
        &mut self,
        file: &'a Media,
        outcome: Result<Copied, Failed>,
        stopped: bool,
    ) -> Result<bool, String> {
        let owner = file.owner();
        if let Some(left) = self.files_left.get_mut(&owner) {
            *left -= 1;
            if *left == 0 {
                self.files_left.remove(&owner);
            }
        }
        self.bytes += file.size;

        match outcome {
            Ok(Copied::Fetched | Copied::Undated(_)) => {
                self.landed.push(file);
                // A Live Photo's clip and an edit have no thumbnail; the
                // photo stands for them.
                if !file.rides_along() {
                    self.latest = Some(file.print());
                }
                Ok(true)
            }
            // It was already on disk but the folder had never been told.
            // Recording it is what stops it being offered as new for ever.
            // Its bytes streamed when they were compared.
            Ok(Copied::Already) => Ok(true),
            Err(Failed::Folder(reason)) => Err(reason),
            // What fits is copied; the rest waits for space. Not a failure,
            // and not the end: the files in flight finish, and a smaller one
            // later in the list may still fit. Said once, at the end.
            Err(Failed::Full) => {
                self.full = true;
                Ok(false)
            }
            // Broken off by Stop: the phone still has all of it.
            Err(Failed::Stopped) => Ok(false),
            // One file, not the end of the run. The rest of the camera roll
            // is still worth copying, and the folder offers this one again.
            Err(failed) => {
                self.lose(&file.name, failed.reason(), stopped);
                Ok(false)
            }
        }
    }

    /// What is left to stream, after `arrived` bytes.
    fn left(&self, arrived: u64) -> u64 {
        self.total_bytes.saturating_sub(arrived)
    }

    fn progress(&self, arrived: u64, eta: Option<u64>) -> Progress {
        Progress {
            done: self.items - self.files_left.len(),
            total: self.items,
            // A retried file streams twice; a failed one may never stream.
            bytes: self.bytes.max(arrived).min(self.total_bytes),
            total_bytes: self.total_bytes,
            eta,
            latest: self.latest.clone(),
        }
    }

    fn report(self, udid: &str, seconds: u64, stopped: bool) -> Report {
        let end = ending(self.fatal, self.full, stopped);
        let landed = Batch::of(self.landed);

        Report {
            imported: landed.items,
            bytes: landed.bytes,
            seconds,
            end,
            newest: landed.newest,
            udid: udid.to_string(),
            // One unreadable file is not a reason to abandon the other nine
            // thousand, so what it was is reported at the end of the run.
            trouble: (!self.lost.is_empty()).then_some(Trouble(self.lost)),
            // Written by whoever started the run, who knows what it ran on.
            name: String::new(),
            details: String::new(),
        }
    }
}

/// The file whose lock says an import is writing into the folder.
const FOLDER_LOCK: &str = ".rollport-lock";

/// Take the folder for this import: None while another import holds it. The
/// lock is the system's, so it never outlives its holder. A folder that
/// cannot be locked at all — some network shares — is imported into without
/// a lock file held.
pub(crate) fn lock_folder(destination: &Path) -> Result<Option<Option<fs::File>>, String> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(destination.join(FOLDER_LOCK))
        .doing("cannot write into the folder")?;

    match file.try_lock() {
        Ok(()) => Ok(Some(Some(file))),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(_)) => Ok(Some(None)),
    }
}

/// How a run ended. A broken folder also raises the stop flag, and a disk
/// that filled up is worth saying over a Stop: either is the news.
fn ending(fatal: Option<String>, full: bool, stopped: bool) -> End {
    match fatal {
        Some(reason) => End::Failed { reason },
        None if full => End::Full,
        None if stopped => End::Stopped,
        None => End::Done,
    }
}

/// Whether a file is worth another attempt. Only one that failed by itself:
/// a folder or a disk that failed it would fail every other file the same way.
fn worth_again(outcome: &Result<Copied, Failed>) -> bool {
    matches!(outcome, Err(Failed::File(_)))
}

/// How long a scratch file, or a copy of the Photos database, sits untouched
/// before it belongs to nobody. A copy writes to its file every fraction of a
/// second, and a read that stalls longer than PATIENCE fails and takes its
/// file with it.
const ABANDONED: Duration = Duration::from_secs(10 * 60);

/// How a scratch file's name starts.
const SCRATCH: &str = ".rollport-copy-";

/// Whether a name is one `new_scratch` gives: the prefix, two numbers and
/// .tmp. A layout may start a photo's name with the prefix too, and the sweep
/// must never take a photo.
fn is_scratch(name: &str) -> bool {
    name.strip_prefix(SCRATCH)
        .and_then(|rest| rest.strip_suffix(".tmp"))
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(pid, count)| {
            [pid, count]
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// A file a copy is written to until it is whole: new, in the destination, so
/// landing it is a rename on the same disk. Another worker may land a file
/// on the same final name, and another window may copy into this folder, so
/// the name holds this process and a count.
fn new_scratch(destination: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{SCRATCH}{}-{next}.tmp", std::process::id());
        let path = destination.join(name);
        match fs::File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// A run that was killed rather than stopped leaves its scratch files behind,
/// and one of them can be four gigabytes. They are hidden, so nothing else
/// will ever mention them. Only the abandoned ones go: another window may be
/// importing into this folder, and a network drive may not honour the lock
/// that would have kept it out.
fn sweep(destination: &Path) {
    let Ok(entries) = fs::read_dir(destination) else {
        return;
    };

    for entry in entries.flatten() {
        if !is_scratch(&entry.file_name().to_string_lossy()) {
            continue;
        }

        // Asked of the file: on Windows the listing's time can be stale.
        let abandoned = fs::metadata(entry.path())
            .and_then(|meta| meta.modified())
            .is_ok_and(|when| when.elapsed().is_ok_and(|age| age > ABANDONED));

        if abandoned {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// What became of one file.
#[derive(Debug)]
pub enum Copied {
    /// Fetched from the phone.
    Fetched,
    /// Fetched, but the disk would not take its date, and says why. It is
    /// kept: the folder knows it by its key, and the photo is whole.
    Undated(String),
    /// The same bytes were already on disk, and the folder can record them.
    Already,
}

/// Why one file did not arrive, and whether the run can go on without it.
#[derive(Debug)]
pub enum Failed {
    /// This file, this time. Another go may work, and the rest of the camera
    /// roll is still worth copying.
    File(String),
    /// The folder or the disk it sits on. Every other file would fail the same
    /// way, so there is nothing to be had from trying nine thousand more.
    Folder(String),
    /// The file would leave the disk too full. The run stops here, and the
    /// rest waits for space.
    Full,
    /// Larger than one file on this disk may be: FAT32 stops at 4 GB. No
    /// other try will fit it, and the rest of the camera roll still does.
    TooLarge,
    /// Its own name is one the folder cannot hold, or the disk cannot: a
    /// character Windows refuses, or more of them than a name may have. No
    /// other try will change it, and every other file has a name of its own.
    Name,
    /// Broken off by Stop. Not a failure, and not worth another go.
    Stopped,
}

impl Failed {
    /// Why, as the report says it.
    fn reason(self) -> String {
        match self {
            Failed::File(reason) | Failed::Folder(reason) => reason,
            Failed::Full => "the disk is full".into(),
            Failed::TooLarge => {
                "too large for this drive: FAT32 drives hold files up to 4 GB".into()
            }
            Failed::Name => "its name cannot be used for a file in this folder".into(),
            Failed::Stopped => "stopped".into(),
        }
    }
}

/// Anything the folder end of a copy says is the end of the run.
trait Local<T> {
    fn on_disk(self, what: &str) -> Result<T, Failed>;
}

impl<T> Local<T> for Result<T, std::io::Error> {
    fn on_disk(self, what: &str) -> Result<T, Failed> {
        self.map_err(|e| match e.kind() {
            // The disk filled while the file was written, by something else or
            // past what the room check saw: the same as not fitting at all.
            std::io::ErrorKind::StorageFull => Failed::Full,
            std::io::ErrorKind::FileTooLarge => Failed::TooLarge,
            // The scratch name is short and plain, so this is the real name:
            // too long for the disk once the layout has added to it.
            std::io::ErrorKind::InvalidFilename => Failed::Name,
            _ => Failed::Folder(format!("{what}: {e}")),
        })
    }
}

pub async fn copy(afc: &mut AfcClient, file: &Media, job: &Job) -> Result<Copied, Failed> {
    let Job {
        destination,
        layout,
        streamed,
        held,
        ..
    } = job;
    let name = &file.name;
    let rendered = render(layout, name, file.taken.naive_local());

    // A layout is checked before a folder is allowed to keep it, but one may
    // have been written into rollport-library.db by hand or by an older run. Leaving the
    // file on the phone and saying why beats writing outside the folder.
    if check_name(&rendered).is_err() {
        // Whose doing it is decides what it ends. A layout that names a
        // plain file no better fails every file, and the run with them. One
        // that names a plain file well was given a name it cannot use: that
        // file stays on the phone, and the rest are still worth copying.
        let plain = render(layout, "IMG_0001.HEIC", file.taken.naive_local());

        return Err(match check_name(&plain) {
            Ok(()) => Failed::Name,
            Err(_) => {
                Failed::Folder("the naming pattern gives this file no name in the folder".into())
            }
        });
    }

    let target = destination.join(rendered);

    // A layout with slashes in it means folders that may not exist yet.
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).on_disk("cannot make the folder")?;
    }

    // The CLI named and dated a file by when it was written on the phone, in
    // this computer's zone, so a folder it filled has it under that name: a
    // Live Photo's clip too. (0.1.0 named a clip by its still's time; its
    // folders know their files by key.)
    let named_before = destination.join(render(layout, name, here(file.mtime).naive_local()));

    if holds(afc, &target, file, job).await?
        || (named_before != target && holds(afc, &named_before, file, job).await?)
    {
        return Ok(Copied::Already);
    }

    // The disk has refused a file this large already: FAT32 stops at 4 GB.
    if file.size > u64::from(u32::MAX) && job.too_large.load(Ordering::Relaxed) {
        return Err(Failed::TooLarge);
    }

    // Room for this file beside the ones still arriving, held until it is
    // whole or gone. While they arrive it waits for them: what they land is
    // what the room is, and they may be smaller than they promised. Alone, a
    // file that does not fit does not fit.
    let mut room_held = loop {
        match Claim::take(held, room(destination), file.size) {
            Ok(room_held) => break room_held,
            Err(arriving) if arriving > 0 => {
                if job.stopped() {
                    return Err(Failed::Stopped);
                }
                tokio::time::sleep(BACKOFF).await;
            }
            Err(_) => return Err(Failed::Full),
        }
    };

    // Nothing half-written survives a failure. `Partial` removes the file on
    // any early return, and is disarmed once the rename has happened.
    struct Partial<'a>(Option<&'a Path>);

    impl Drop for Partial<'_> {
        fn drop(&mut self) {
            if let Some(path) = self.0 {
                let _ = fs::remove_file(path);
            }
        }
    }

    let (partial, sink) = new_scratch(destination).on_disk("cannot write the file")?;
    let mut clean = Partial(Some(&partial));
    let sink = tokio::fs::File::from_std(sink);

    let mut handle = within(
        "cannot open the file on the iPhone",
        afc.open(&*file.path, AfcFopenMode::RdOnly),
    )
    .await
    .map_err(Failed::File)?;

    // Every way out of the read closes the handle. idevice asserts when a file
    // descriptor is dropped unclosed, so a `?` straight out of the loop is a
    // panicked worker in a dev build and a leaked descriptor in the one we
    // ship — and either way a file that is never reported.
    let read: Result<u64, Failed> = async {
        let mut sink = sink;
        loop {
            // Between files is too late to stop when the file is a four-gigabyte
            // video. What has arrived of it goes when `Partial` does.
            if job.stopped() {
                return Err(Failed::Stopped);
            }

            let bytes = within("cannot read the file", handle.read_n(CHUNK))
                .await
                .map_err(Failed::File)?;

            if bytes.is_empty() {
                break;
            }

            sink.write_all(&bytes)
                .await
                .on_disk("cannot write the file")?;
            streamed.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            room_held.wrote(bytes.len() as u64);
        }

        // write_all only fills tokio's buffer: the last chunk's error arrives
        // here or nowhere, and on a full disk that chunk is the short one.
        sink.flush().await.on_disk("cannot write the file")?;

        // rollport-library.db says the photo is here once it is recorded, and that record
        // is synced. The photo has to be on the disk before the record is.
        sink.sync_data().await.on_disk("cannot write the file")?;

        // What the disk holds, not what the phone sent.
        Ok(sink
            .metadata()
            .await
            .on_disk("cannot write the file")?
            .len())
    }
    .await;

    let closed = within("cannot close the file", handle.close())
        .await
        .map_err(Failed::File);

    // What went wrong with the file first, and only then what went wrong with
    // letting go of it.
    let written = read?;
    closed?;

    // A short read or a short write is a truncated photo. Cheaper to catch
    // here than to leave a half file behind under a name that says it is whole.
    if written != file.size {
        return Err(Failed::File(format!(
            "only {written} of {} bytes arrived",
            file.size
        )));
    }

    // Only a whole file gets the real name.
    let target = job.claim(file, target)?;

    // A rename refused for a moment, as Windows does while a scanner has the
    // file open, is tried again here, so the file is not fetched again; one
    // still refused is this file's failure.
    let mut renamed = fs::rename(&partial, &target);
    for _ in 0..3 {
        if renamed.is_ok() {
            break;
        }
        tokio::time::sleep(BACKOFF).await;
        renamed = fs::rename(&partial, &target);
    }
    if let Err(e) = renamed {
        // The name was reserved for a file that never made it.
        let _ = fs::remove_file(&target);
        return Err(Failed::File(format!("cannot rename the file: {e}")));
    }

    clean.0 = None;

    // A disk that will not take a date still keeps the whole photo.
    match stamp(&target, file.taken) {
        Ok(()) => Ok(Copied::Fetched),
        Err(e) => Ok(Copied::Undated(e.to_string())),
    }
}

/// Whether this file on disk is that one from the phone: the same bytes. An
/// edit can keep its time and size while its bytes change, so only a file
/// that `may_hold` it is read, and what is read counts as streamed.
async fn holds(afc: &mut AfcClient, path: &Path, file: &Media, job: &Job) -> Result<bool, Failed> {
    if !may_hold(path, file) {
        return Ok(false);
    }
    let Ok(mut local) = tokio::fs::File::open(path).await else {
        return Ok(false);
    };
    let mut remote = within(
        "cannot open the file on the iPhone",
        afc.open(&*file.path, AfcFopenMode::RdOnly),
    )
    .await
    .map_err(Failed::File)?;

    let same = async {
        let mut remaining = file.size;
        let mut buffer = vec![0; CHUNK];
        loop {
            if job.stopped() {
                return Err(Failed::Stopped);
            }
            let bytes = within("cannot read the file", remote.read_n(CHUNK))
                .await
                .map_err(Failed::File)?;
            job.streamed
                .fetch_add(bytes.len() as u64, Ordering::Relaxed);
            if bytes.is_empty() {
                return Ok(remaining == 0 && next_is(&mut local, &mut buffer, &bytes).await);
            }
            let Some(left) = remaining.checked_sub(bytes.len() as u64) else {
                return Ok(false);
            };
            if !next_is(&mut local, &mut buffer, &bytes).await {
                return Ok(false);
            }
            remaining = left;
        }
    }
    .await;
    let closed = within("cannot close the file", remote.close())
        .await
        .map_err(Failed::File);
    let same = same?;
    closed?;
    Ok(same)
}

/// Whether the file on disk goes on with these bytes; with none, whether it
/// ends here.
async fn next_is(local: &mut (impl AsyncRead + Unpin), buffer: &mut [u8], bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return matches!(local.read(&mut buffer[..1]).await, Ok(0));
    }
    let local_bytes = &mut buffer[..bytes.len()];
    local.read_exact(local_bytes).await.is_ok() && local_bytes == bytes
}

/// Whether this file on disk can be that one from the phone: the same size,
/// and dated with either of its times to the second. FAT32 keeps a date in
/// steps of two seconds, rounded down, so the even second below counts too.
fn may_hold(path: &Path, file: &Media) -> bool {
    fs::metadata(path).is_ok_and(|on_disk| {
        on_disk.is_file()
            && on_disk.len() == file.size
            && on_disk.modified().is_ok_and(|when| {
                let second = chrono::DateTime::<chrono::Utc>::from(when).timestamp();
                [file.taken.timestamp(), file.mtime.and_utc().timestamp()]
                    .into_iter()
                    // FAT32 keeps even seconds: macOS and Linux round down,
                    // Windows up.
                    .any(|wanted| (second - wanted).abs() <= 1)
            })
    })
}

/// Dates a file: when it was changed, and on macOS and Windows when it was
/// created, which Explorer and Windows Photos sort by. Linux keeps no
/// settable creation date. Windows asks only for the right to change its
/// attributes: asking to write it is refused while OneDrive, the indexer or
/// a virus scanner has the new file open.
fn stamp(path: &Path, when: chrono::DateTime<chrono::FixedOffset>) -> std::io::Result<()> {
    let mut options = fs::File::options();
    options.write(true);

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES);
    }

    let when = SystemTime::from(when);
    let times = fs::FileTimes::new().set_modified(when);

    #[cfg(target_os = "macos")]
    let times = std::os::macos::fs::FileTimesExt::set_created(times, when);
    #[cfg(windows)]
    let times = std::os::windows::fs::FileTimesExt::set_created(times, when);

    options.open(path)?.set_times(times)
}

/// One file's share of the room on the disk, from before its first byte
/// until it is whole or gone.
/// `held` is what the files arriving have still to write: what they have
/// written, the room on the disk already counts.
struct Claim<'a> {
    held: &'a Mutex<u64>,
    left: u64,
}

impl<'a> Claim<'a> {
    /// Err when the file does not fit beside the ones arriving, with what
    /// they have still to write: none, and it does not fit at all.
    fn take(held: &'a Mutex<u64>, room: u64, size: u64) -> Result<Self, u64> {
        let mut total = held.lock().unwrap_or_else(|e| e.into_inner());

        if total.saturating_add(size) > room {
            return Err(*total);
        }

        *total += size;
        Ok(Self { held, left: size })
    }

    /// These bytes are on the disk now, and in the room it reports.
    fn wrote(&mut self, bytes: u64) {
        let bytes = bytes.min(self.left);
        self.left -= bytes;
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) -= bytes;
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) -= self.left;
    }
}

/// A name nothing else has taken, suffixed _1, _2 and so on.
pub fn claim(target: PathBuf) -> Result<PathBuf, Failed> {
    for n in 0.. {
        if let Some(name) = take(suffixed(&target, n))? {
            return Ok(name);
        }
    }

    unreachable!()
}

/// The name, or None when something else has it. Taken by making the file,
/// not by finding the name free: two workers asking the same question a
/// moment apart both hear yes, and the second one lands on the first one's
/// photo. Creating it is the question and the answer in one step.
fn take(name: PathBuf) -> Result<Option<PathBuf>, Failed> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&name)
    {
        Ok(_) => Ok(Some(name)),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(e).on_disk("cannot write the file"),
    }
}

/// The name with `_n` before its extension: the n-th to want it. The first
/// keeps it as it is.
fn suffixed(target: &Path, n: usize) -> PathBuf {
    if n == 0 {
        return target.to_path_buf();
    }

    let mut name = target.file_stem().unwrap_or_default().to_os_string();
    name.push(format!("_{n}"));
    if let Some(extension) = target.extension() {
        name.push(".");
        name.push(extension);
    }

    target.with_file_name(name)
}

pub const RETRY: Duration = Duration::from_secs(1);

/// How long usbmuxd may list no phone while one is on the cable before it
/// counts as hung: udev starts it within about a second of the plug.
const SILENT: Duration = Duration::from_secs(5);

/// Whether the USB bus holds an iPhone, iPad or iPod, read from sysfs. Where
/// there is no sysfs, as on a Mac or Windows, never.
fn iphone_on_usb() -> bool {
    let Ok(devices) = fs::read_dir("/sys/bus/usb/devices") else {
        return false;
    };
    devices.flatten().any(|device| {
        let read = |name| fs::read_to_string(device.path().join(name)).unwrap_or_default();
        is_iphone(read("idVendor").trim(), read("idProduct").trim())
    })
}

/// The products usbmuxd's own udev rule starts it for: 05ac:12[9a]x and
/// 05ac:190[1-5]. A Mac's built-in keyboard is Apple too, and is not one.
fn is_iphone(vendor: &str, product: &str) -> bool {
    let product = product.to_ascii_lowercase();
    let bytes = product.as_bytes();
    vendor.eq_ignore_ascii_case("05ac")
        && bytes.len() == 4
        && bytes[3].is_ascii_hexdigit()
        && (product.starts_with("129")
            || product.starts_with("12a")
            || (product.starts_with("190") && (b'1'..=b'5').contains(&bytes[3])))
}

/// How often a phone that waits for trust is asked again. Each question is a
/// fresh pairing request, keys and all: every second is faster than a person
/// can reach for a phone, and in a debug build the keys alone cost more.
const ASK_AGAIN: Duration = Duration::from_secs(3);

pub fn watch(app: AppHandle) {
    loop {
        // A new runtime each time, so a panic leaves nothing of the last one
        // running: dropping it cancels every ask.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build the usbmuxd runtime");

        match std::panic::catch_unwind(AssertUnwindSafe(|| runtime.block_on(watch_once(&app)))) {
            Ok(Ok(())) => {}
            // On Linux, udev starts usbmuxd when an iPhone is plugged in and
            // stops it after the last one leaves: silence there means no phone.
            #[cfg(target_os = "linux")]
            Ok(Err(_)) if !iphone_on_usb() => heard(&app, Devices::Listed(Vec::new())),
            Ok(Err(reason)) => heard(&app, Devices::Unavailable { reason }),
            Err(panic) => heard(
                &app,
                Devices::Unavailable {
                    reason: format!("the iPhone watcher failed: {}", said(panic)),
                },
            ),
        }

        std::thread::sleep(RETRY);
    }
}

async fn watch_once(app: &AppHandle) -> Result<(), String> {
    // USBMUXD_SOCKET_ADDRESS moves every connection, as it does for
    // libimobiledevice's tools.
    let addr = UsbmuxdAddr::from_env_var().doing("bad usbmuxd address")?;
    let mut muxer = within("usbmuxd is unreachable", addr.connect(0)).await?;
    // usbmuxd replays an Attached for every device already plugged in, so this
    // reports the current state before it reports any change.
    let mut events = within("usbmuxd is unreachable", muxer.listen()).await?;
    heard(app, Devices::Listed(Vec::new()));

    // Each attached phone with its status once known. Asks run beside this
    // loop, so an unplug is heard while a phone is still being asked.
    struct Attached {
        id: u32,
        status: Option<Device>,
        asking: AbortHandle,
    }
    let mut roster: Vec<Attached> = Vec::new();
    let mut asks = JoinSet::new();
    let (answer, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let mut check = tokio::time::interval(SILENT);
    let mut alone = false;

    loop {
        tokio::select! {
            // usbmuxd can hang and still take connections, listing nothing:
            // an iPhone on the cable and none listed, twice in a row, is that.
            _ = check.tick() => {
                let was = alone;
                alone = roster.is_empty() && iphone_on_usb();
                if was && alone {
                    heard(app, Devices::Unavailable { reason: "usbmuxd lists no iPhone, but one is plugged in".into() });
                } else if was && roster.is_empty() {
                    // Unplugged while usbmuxd stays quiet: nothing to see.
                    heard(app, Devices::Listed(Vec::new()));
                }
                continue;
            }
            event = events.next() => match event {
                // A phone that is also paired over Wi-Fi is attached twice, once
                // per transport, under one udid. This app imports over the
                // cable, and the window would list the same phone twice.
                Some(Ok(UsbmuxdListenEvent::Connected(device)))
                    if device.connection_type != Connection::Usb => continue,
                Some(Ok(UsbmuxdListenEvent::Connected(device))) => {
                    roster.push(Attached {
                        id: device.device_id,
                        status: None,
                        asking: asks.spawn(ask(device, answer.clone())),
                    });
                    continue;
                }
                Some(Ok(UsbmuxdListenEvent::Disconnected(id))) => roster.retain(|attached| {
                    let stays = attached.id != id;
                    if !stays {
                        attached.asking.abort();
                    }
                    stays
                }),
                Some(Err(e)) => return Err(format!("usbmuxd is unreachable: {e}")),
                None => return Ok(()),
            },
            Some((id, status)) = answers.recv() => {
                // usbmuxd gives a new id on every attach, so an answer from a
                // phone that has left finds nothing here.
                let Some(entry) = roster.iter_mut().find(|attached| attached.id == id) else {
                    continue;
                };
                if let Device::Waiting { need: Need::Failed { reason }, .. } = &status {
                    crate::note(app, &format!("cannot connect to the iPhone: {reason}"));
                }
                entry.status = Some(status);
            }
        }

        // A JoinSet keeps each finished ask until it is joined.
        while asks.try_join_next().is_some() {}

        heard(
            app,
            Devices::Listed(
                roster
                    .iter()
                    .filter_map(|attached| attached.status.clone())
                    .collect(),
            ),
        );
    }
}

/// Land what usbmuxd said, and read the phone it made ready.
fn heard(app: &AppHandle, devices: Devices) {
    if let Devices::Unavailable { reason } = &devices {
        crate::note(app, &format!("cannot see iPhones: {reason}"));
    }
    follow(app, with(app, |state| state.heard(devices)))
}

/// Ask one phone for its status, and again while a person can still answer it
/// on the phone: trust is granted there and usbmuxd says nothing about it.
async fn ask(device: UsbmuxdDevice, answer: UnboundedSender<(u32, Device)>) {
    loop {
        let status = status_of(&device).await;
        let again = asks_again(&status);

        if answer.send((device.device_id, status)).is_err() || !again {
            return;
        }

        tokio::time::sleep(ASK_AGAIN).await;
    }
}

/// A phone worth asking again. One that refused trust only asks again once it
/// is plugged in again, and every question is a fresh pairing request.
fn asks_again(status: &Device) -> bool {
    matches!(status, Device::Waiting { need, .. } if *need != Need::Replug)
}

async fn status_of(device: &UsbmuxdDevice) -> Device {
    match describe(device).await {
        Ok((name, version)) => Device::Ready {
            udid: device.udid.clone(),
            name,
            version,
        },
        Err(need) => Device::Waiting {
            udid: device.udid.clone(),
            need,
        },
    }
}

/// The device's name and iOS version, from one lockdown session.
pub async fn describe(device: &UsbmuxdDevice) -> Result<(String, String), Need> {
    let addr = UsbmuxdAddr::from_env_var().doing("bad usbmuxd address")?;
    let provider = device.to_provider(addr, "rollport");

    // Without a trusted pairing there is no pairing file. macOS writes one when
    // Finder meets the phone and the Apple service does it on Windows, but
    // nothing does on Linux, and nothing does anywhere once trust has been
    // reset. So when there is none we ask for it ourselves, which is the thing
    // that puts the Trust prompt on the phone.
    let pairing = match tokio::time::timeout(TRUST, provider.get_pairing_file()).await {
        Ok(Ok(pairing)) => pairing,
        _ => trust(device).await?,
    };

    let mut lockdown = within(
        "lockdown refused the connection",
        LockdownClient::connect(&provider),
    )
    .await?;

    // A record usbmuxd still holds but the phone has forgotten — trust reset on
    // the phone, or a record carried over from another machine. Lockdown says
    // InvalidHostID and will go on saying it every three seconds for ever, so
    // the record is asked for again, which is what puts the prompt back.
    let refused = match tokio::time::timeout(PATIENCE, lockdown.start_session(&pairing)).await {
        Ok(Ok(_)) => None,
        Ok(Err(refused)) => Some(refused),
        Err(_) => {
            return Err(Need::from(
                "lockdown refused the session: the iPhone stopped responding".to_string(),
            ));
        }
    };

    if let Some(refused) = refused {
        // Trusted, but locked: the same ask as a locked phone that has not
        // paired yet, not a failure. Only an unknown host goes on to pair.
        if !matches!(refused, IdeviceError::InvalidHostID) {
            return Err(refusal("lockdown refused the session", refused));
        }

        let pairing = trust(device).await?;

        lockdown = within(
            "lockdown refused the connection",
            LockdownClient::connect(&provider),
        )
        .await?;

        within(
            "lockdown refused the session",
            lockdown.start_session(&pairing),
        )
        .await?;
    }

    let name = value(&mut lockdown, "DeviceName").await?;
    let version = value(&mut lockdown, "ProductVersion").await?;

    Ok((name, version))
}

/// Ask the phone to trust this computer, and keep its answer.
///
/// The prompt this raises is answered by a person holding the phone, so this
/// asks once and reports what the phone said rather than standing there
/// waiting: the watcher comes back in a moment and asks again. What comes back
/// goes to usbmuxd, so the trust granted here is the trust every later run and
/// every other tool on this computer sees.
async fn trust(device: &UsbmuxdDevice) -> Result<PairingFile, Need> {
    let addr = UsbmuxdAddr::from_env_var().doing("bad usbmuxd address")?;
    let mut muxer = within("usbmuxd is unreachable", addr.connect(0)).await?;
    let provider = device.to_provider(addr, "rollport");

    // usbmuxd's own name for this computer. Using it as the host identity makes
    // the pairing the same on every run without the app having to remember
    // anything of its own.
    let buid = within("usbmuxd gave no host identity", muxer.get_buid()).await?;

    let mut lockdown = within(
        "lockdown refused the connection",
        LockdownClient::connect(&provider),
    )
    .await?;

    match tokio::time::timeout(TRUST, lockdown.pair_once(&buid, &buid, None)).await {
        Ok(Ok(pairing)) => {
            let record = pairing
                .clone()
                .serialize()
                .doing("cannot read the pairing back")?;

            within(
                "usbmuxd would not save the pairing",
                muxer.save_pair_record(&device.udid, record),
            )
            .await?;

            Ok(pairing)
        }
        Ok(Err(refused)) => Err(need_of(Some(refused))),
        Err(_) => Err(need_of(None)),
    }
}

/// What a phone that would not pair asks of the person: its refusal, or None
/// when it gave no answer in time.
fn need_of(refused: Option<IdeviceError>) -> Need {
    match refused {
        // The prompt is on the phone and nobody has answered it yet, or not
        // in time. The watcher asks again.
        Some(IdeviceError::PairingDialogResponsePending) | None => Need::Trust,
        // Refused: the phone asks again only after a replug.
        Some(IdeviceError::UserDeniedPairing) => Need::Replug,
        // A locked phone cannot show the prompt.
        Some(e) => refusal("the iPhone would not pair", e),
    }
}

pub async fn value(lockdown: &mut LockdownClient, key: &str) -> Result<String, String> {
    within(
        &format!("lockdown gave no {key}"),
        lockdown.get_value(Some(key), None),
    )
    .await?
    .into_string()
    .ok_or_else(|| format!("{key} was not a string"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file's own name, without the folders it sat in.
    fn name_of(path: &str) -> &str {
        path.rsplit('/').next().unwrap_or(path)
    }

    #[test]
    fn only_the_products_usbmuxd_serves_count_as_an_iphone() {
        assert!(is_iphone("05ac", "12a8")); // iPhone
        assert!(is_iphone("05AC", "129A")); // older iPad, upper case
        assert!(is_iphone("05ac", "1905"));
        assert!(!is_iphone("05ac", "1906"));
        assert!(!is_iphone("05ac", "0262")); // a MacBook's own keyboard
        assert!(!is_iphone("05ac", "8600")); // T1 chip: usbmuxd, but no photos
        assert!(!is_iphone("1234", "12a8"));
        assert!(!is_iphone("05ac", "12a"));
    }

    #[test]
    fn a_disk_that_fills_while_writing_is_full_not_failed() {
        let full: Result<(), std::io::Error> =
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull));
        assert!(matches!(
            full.on_disk("cannot write the file"),
            Err(Failed::Full)
        ));

        let denied: Result<(), std::io::Error> =
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(matches!(
            denied.on_disk("cannot write the file"),
            Err(Failed::Folder(_))
        ));

        // A FAT32 drive refuses a file over 4 GB: that file, not the run.
        let fat32: Result<(), std::io::Error> =
            Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
        assert!(matches!(
            fat32.on_disk("cannot write the file"),
            Err(Failed::TooLarge)
        ));

        // A name longer than the disk allows: that file too, not the run.
        let long: Result<(), std::io::Error> =
            Err(std::io::Error::from(std::io::ErrorKind::InvalidFilename));
        assert!(matches!(
            long.on_disk("cannot write the file"),
            Err(Failed::Name)
        ));
    }

    #[test]
    fn a_file_holds_its_room_until_it_is_whole_or_gone() {
        let held = Mutex::new(0);

        // More than the disk can give, with nothing arriving: it does not fit.
        assert_eq!(Claim::take(&held, 100, 101).err(), Some(0));
        assert_eq!(*held.lock().unwrap(), 0);

        // Two files that fit only one at a time: the second is told what the
        // first has still to write, and waits.
        let mut first = Claim::take(&held, 100, 51).expect("fits alone");
        assert_eq!(Claim::take(&held, 100, 51).err(), Some(51));

        // What it writes leaves the hold and shows in the disk's room instead,
        // so it is not counted twice.
        first.wrote(31);
        assert_eq!(*held.lock().unwrap(), 20);
        let second = Claim::take(&held, 100 - 31, 49).expect("fits beside it");
        drop(first);
        assert_eq!(*held.lock().unwrap(), 49);
        drop(second);
        assert_eq!(*held.lock().unwrap(), 0);
    }

    #[test]
    fn a_file_is_lost_only_while_the_run_goes_on() {
        let mut lost = Tally::new(&[]);
        lost.lose("IMG_0001.HEIC", "timed out".into(), false);
        lost.lose("IMG_0002.HEIC", "gone".into(), false);
        lost.lose("IMG_0003.HEIC", "stopped".into(), true);

        let trouble = lost.report("", 0, false).trouble.expect("two were lost");
        assert_eq!(
            trouble.0,
            [
                ("IMG_0001.HEIC".to_string(), "timed out".to_string()),
                ("IMG_0002.HEIC".to_string(), "gone".to_string()),
            ]
        );

        let mut stopped = Tally::new(&[]);
        stopped.crashed(true);
        assert!(stopped.report("", 0, true).trouble.is_none());
    }

    /// Learned on real phones; each answer is a different thing to tell the
    /// person, and testing one by hand means refusing Trust on a phone.
    #[test]
    fn a_refusal_to_pair_says_what_to_do() {
        assert!(matches!(need_of(None), Need::Trust));
        assert!(matches!(
            need_of(Some(IdeviceError::PairingDialogResponsePending)),
            Need::Trust
        ));
        assert!(matches!(
            need_of(Some(IdeviceError::UserDeniedPairing)),
            Need::Replug
        ));
        assert!(matches!(
            need_of(Some(IdeviceError::PasswordProtected)),
            Need::Unlock
        ));
        assert!(matches!(
            need_of(Some(IdeviceError::InvalidHostID)),
            Need::Failed { .. }
        ));
    }

    /// A second import into the folder waits for the first to let go.
    #[test]
    fn one_import_at_a_time_writes_into_a_folder() {
        let dir = std::env::temp_dir().join(format!("rollport-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Busy is not broken: None, not an error.
        let first = lock_folder(&dir).unwrap();
        assert!(matches!(first, Some(Some(_))));
        assert!(lock_folder(&dir).unwrap().is_none());

        drop(first);
        assert!(lock_folder(&dir).unwrap().is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_ends_with_its_news_first() {
        let folder = || Some("cannot write the file".to_string());

        for (fatal, full, stopped, end) in [
            (folder(), true, true, "failed"),
            (folder(), false, false, "failed"),
            (None, true, true, "full"),
            (None, false, true, "stopped"),
            (None, false, false, "done"),
        ] {
            let said = match ending(fatal, full, stopped) {
                End::Failed { .. } => "failed",
                End::Full => "full",
                End::Stopped => "stopped",
                End::Done => "done",
                End::Unplugged => "unplugged",
                End::Busy => "busy",
            };
            assert_eq!(said, end);
        }
    }

    #[test]
    fn only_a_file_that_failed_by_itself_is_tried_again() {
        assert!(worth_again(&Err(Failed::File("timed out".into()))));
        assert!(!worth_again(&Err(Failed::Folder("read-only".into()))));
        assert!(!worth_again(&Err(Failed::Full)));
        assert!(!worth_again(&Ok(Copied::Fetched)));
        assert!(!worth_again(&Ok(Copied::Already)));
    }

    #[test]
    fn time_left_waits_then_holds_then_follows_a_real_change() {
        // Nothing in the first seconds, however sure the rate looks.
        assert_eq!(requote(None, Some(100.0), 1.0), None);

        let first = requote(None, Some(100.0), 3.0);
        assert_eq!(first, Some((100.0, 3.0)));

        // Within the five seconds the quote stands, even far off.
        assert_eq!(requote(first, Some(300.0), 7.0), first);

        // Later, a fresh estimate close to the count-down keeps it.
        assert_eq!(requote(first, Some(93.0), 10.0), first);

        // A fresh one well away from it replaces it.
        assert_eq!(requote(first, Some(150.0), 10.0), Some((150.0, 10.0)));

        // No rate to judge by leaves the quote as it was.
        assert_eq!(requote(first, None, 20.0), first);
    }

    /// 500 MB at a steady 10 MB a second: after 20 s, 30 s are left. A phone
    /// that then slows to half that is believed within a few seconds: 200 MB
    /// at 5 MB a second is 40 s.
    #[test]
    fn the_time_left_follows_the_speed() {
        const MB: u64 = 1_000_000;
        let mut time_left = TimeLeft::default();
        let mut arrived = 0;
        let mut eta = None;
        for tick in 1..=40u64 {
            arrived += if tick <= 20 { 10 * MB } else { 5 * MB };
            eta = time_left.at(tick as f64, arrived, 500 * MB - arrived);
            if tick == 20 {
                assert!(eta.is_some_and(|eta| (29..=30).contains(&eta)), "{eta:?}");
            }
        }
        assert!(eta.is_some_and(|eta| (34..=40).contains(&eta)), "{eta:?}");
    }

    fn when(text: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    /// Two workers, one rendered name, no filesystem to look at by hand.
    #[test]
    fn one_name_cannot_be_claimed_twice() {
        let dir = std::env::temp_dir().join(format!("rollport-claim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let wanted = dir.join("IMG_0001.HEIC");

        assert_eq!(claim(wanted.clone()).unwrap(), wanted);
        assert_eq!(claim(wanted.clone()).unwrap(), dir.join("IMG_0001_1.HEIC"));
        assert_eq!(claim(wanted).unwrap(), dir.join("IMG_0001_2.HEIC"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// A name with no extension, or with dots in its stem, gets its number
    /// before the last dot only.
    #[test]
    fn a_second_name_keeps_its_dots_and_its_lack_of_extension() {
        let dir = std::env::temp_dir().join(format!("rollport-dots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        for (wanted, second) in [("IMG", "IMG_1"), ("a.b.HEIC", "a.b_1.HEIC")] {
            claim(dir.join(wanted)).unwrap();
            assert_eq!(claim(dir.join(wanted)).unwrap(), dir.join(second));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    /// A Live Photo's still and clip keep one name, whichever of the two
    /// finds its own taken, also when two Live Photos of one name arrive in
    /// the same run (the camera starts again at IMG_0001 after IMG_9999).
    #[test]
    fn a_live_photo_keeps_one_name_when_one_is_taken() {
        let dir = std::env::temp_dir().join(format!("rollport-pair-{}", std::process::id()));
        let named = |job: &Job, file: &Media| {
            let name = job.claim(file, dir.join(&file.name)).unwrap();
            name.file_name().unwrap().to_string_lossy().into_owned()
        };
        let pair = |folder: &str| {
            [
                tallied("IMG_0001.HEIC", Kind::LivePhoto),
                tallied("IMG_0001.MOV", Kind::LiveVideo),
            ]
            .map(|file| Media {
                path: file.path.replace("100APPLE", folder),
                ..file
            })
        };

        for (taken, first) in [("IMG_0001.MOV", 0), ("IMG_0001.HEIC", 1)] {
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            // Something else, of another size.
            fs::write(dir.join(taken), [0; 7]).unwrap();

            let files = pair("100APPLE");
            let job = Job::new("", &dir, "{name}", files.to_vec(), Arc::default());
            let second = 1 - first;
            assert_eq!(
                named(&job, &files[first]),
                files[first].name.replace(".", "_1.")
            );
            assert_eq!(
                named(&job, &files[second]),
                files[second].name.replace(".", "_1.")
            );
        }

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let [a_still, a_clip] = pair("100APPLE");
        let [b_still, b_clip] = pair("110APPLE");
        let all = vec![
            a_still.clone(),
            a_clip.clone(),
            b_still.clone(),
            b_clip.clone(),
        ];
        let job = Job::new("", &dir, "{name}", all, Arc::default());
        assert_eq!(named(&job, &a_still), "IMG_0001.HEIC");
        assert_eq!(named(&job, &b_clip), "IMG_0001_1.MOV");
        assert_eq!(named(&job, &a_clip), "IMG_0001.MOV");
        assert_eq!(named(&job, &b_still), "IMG_0001_1.HEIC");

        // The still is already in the folder from a run that was not
        // recorded: the clip lands beside it.
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let [still, clip] = pair("100APPLE");
        fs::write(dir.join(&still.name), [0; 1]).unwrap();
        stamp(&dir.join(&still.name), still.taken).unwrap();
        let job = Job::new(
            "",
            &dir,
            "{name}",
            vec![still, clip.clone()],
            Arc::default(),
        );
        assert_eq!(named(&job, &clip), "IMG_0001.MOV");

        let _ = fs::remove_dir_all(&dir);
    }

    /// A refusal is answered on the phone only after a replug: asking again
    /// would put a new Trust prompt on it every few seconds.
    #[test]
    fn a_phone_that_refused_trust_is_not_asked_again() {
        let waiting = |need| Device::Waiting {
            udid: "a".into(),
            need,
        };
        assert!(!asks_again(&waiting(Need::Replug)));
        assert!(asks_again(&waiting(Need::Trust)));
        assert!(asks_again(&waiting(Need::Unlock)));
        assert!(asks_again(&waiting(Need::Failed {
            reason: "lockdown".into()
        })));
        assert!(!asks_again(&Device::Ready {
            udid: "a".into(),
            name: "iPhone".into(),
            version: "26.1".into(),
        }));
    }

    #[test]
    fn the_video_half_of_a_live_photo_is_marked() {
        let file = |path: &str| Media::at(path, "2026-09-02 15:04:11");

        let mut media = vec![
            file("/DCIM/100APPLE/IMG_0001.HEIC"),
            file("/DCIM/100APPLE/IMG_0001.MOV"),
            file("/DCIM/100APPLE/IMG_0002.MOV"),
            file("/DCIM/101APPLE/IMG_0001.MOV"),
            // A ProRAW Live Photo.
            file("/DCIM/102APPLE/IMG_0003.DNG"),
            file("/DCIM/102APPLE/IMG_0003.MOV"),
        ];

        mark_live_videos(&mut media, None);

        let kinds: Vec<Kind> = media.iter().map(|file| file.kind).collect();
        // Only the .mov sharing a name with an image in its own folder, and
        // that image, even where Photos gave no kind.
        assert_eq!(
            kinds,
            [
                Kind::LivePhoto,
                Kind::LiveVideo,
                Kind::Video,
                Kind::Video,
                Kind::LivePhoto,
                Kind::LiveVideo
            ]
        );
    }

    /// The clip is written a second or more after its still. Named with its
    /// own time, the pair would get two names, and other apps would show a
    /// photo and a separate video.
    #[test]
    fn a_live_photo_clip_is_named_and_dated_with_its_still() {
        let file = |path: &str, at: &str| Media {
            hidden: false,
            favorite: false,
            path: path.into(),
            name: name_of(path).into(),
            size: 1,
            mtime: when(at),
            taken: when(at).and_utc().fixed_offset(),
            kind: Kind::Photo,
        };

        let mut media = vec![
            file("/DCIM/100APPLE/IMG_0001.HEIC", "2026-09-02 23:59:59"),
            file("/DCIM/100APPLE/IMG_0001.MOV", "2026-09-03 00:00:02"),
            file("/DCIM/100APPLE/IMG_0002.MOV", "2026-09-03 00:00:02"),
        ];

        mark_live_videos(&mut media, None);

        let layout = "{mtime:%Y-%m-%d_%H-%M-%S}_{name}";
        let names: Vec<String> = media
            .iter()
            .map(|file| render(layout, &file.name, file.taken.naive_local()))
            .collect();
        assert_eq!(
            names,
            [
                "2026-09-02_23-59-59_IMG_0001.HEIC",
                "2026-09-02_23-59-59_IMG_0001.MOV",
                // A film keeps its own time.
                "2026-09-03_00-00-02_IMG_0002.MOV",
            ]
        );

        // Its own time is still what says whether the file is on disk.
        assert_eq!(media[1].mtime, when("2026-09-03 00:00:02"));
    }

    /// The tables and columns as iOS 27 has them, with the rows a camera roll
    /// gives: a Live Photo from a trip, an edited photo saved from a chat years
    /// after it was taken, a screenshot with no zone, one in Recently Deleted,
    /// a burst, and a screen recording.
    fn photos_sqlite(dir: &Path) -> PathBuf {
        let path = dir.join("Photos.sqlite");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                 ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP, ZTRASHEDSTATE INTEGER,
                 ZAVALANCHEUUID VARCHAR, ZVISIBILITYSTATE INTEGER, ZKINDSUBTYPE INTEGER,
                 ZADJUSTMENTSSTATE INTEGER);
             CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY,
                 ZASSET INTEGER, ZTIMEZONEOFFSET INTEGER);
             INSERT INTO ZASSET VALUES
                 (1, 'DCIM/100APPLE', 'IMG_0001.HEIC', 810000000.25, 0, NULL, 0, 2, 0),
                 (2, 'DCIM/100APPLE', 'IMG_0002.JPG', 560000000, 0, NULL, 0, 0, 3),
                 (3, 'DCIM/100APPLE', 'IMG_0003.PNG', 810000000, NULL, NULL, 0, 10, NULL),
                 (4, 'DCIM/100APPLE', 'IMG_0004.HEIC', 810000000, 1, NULL, 0, 0, 0),
                 (5, 'PhotoData/CPLAssets', 'IMG_0005.HEIC', 810000000, 0, NULL, 0, 0, 0),
                 (6, 'DCIM/100APPLE', 'IMG_0006.HEIC', 810000000, 0, 'b', 0, 0, 0),
                 (7, 'DCIM/100APPLE', 'IMG_0007.HEIC', 810000000, 0, 'b', 2, 0, 0),
                 (8, 'DCIM/100APPLE', 'IMG_0008.MP4', 810000000, 0, NULL, 0, 103, 0);
             INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES
                 (1, 1, 32400), (2, 2, 3600), (3, 3, NULL), (4, 4, 3600);
             ALTER TABLE ZASSET ADD COLUMN ZHIDDEN INTEGER;",
        )
        .unwrap();
        path
    }

    /// The copy is opened read-only, and still sees what sits in its -wal.
    #[test]
    fn photos_read_what_its_wal_holds() {
        let dir = std::env::temp_dir().join(format!("rollport-wal-test-{}", std::process::id()));
        let copy = dir.join("copy");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&copy).unwrap();

        let path = dir.join("Photos.sqlite");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                 ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP);
             CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY,
                 ZASSET INTEGER, ZTIMEZONEOFFSET INTEGER);
             INSERT INTO ZASSET VALUES (1, 'DCIM/100APPLE', 'IMG_0001.HEIC', 810000000);
             ALTER TABLE ZASSET ADD COLUMN ZHIDDEN INTEGER;",
        )
        .unwrap();
        // As the phone has them: the database and its -wal, no -shm.
        fs::copy(&path, copy.join("Photos.sqlite")).unwrap();
        fs::copy(
            dir.join("Photos.sqlite-wal"),
            copy.join("Photos.sqlite-wal"),
        )
        .unwrap();
        drop(db);

        let (known, _) = read_photos(&copy.join("Photos.sqlite")).unwrap();
        // Opened read-only: a read-write close folds the -wal in and deletes
        // it, which a database in use by Photos must never see.
        let kept = copy.join("Photos.sqlite-wal").exists();
        let _ = fs::remove_dir_all(&dir);
        assert!(known.contains_key("/DCIM/100APPLE/IMG_0001.HEIC"));
        assert!(kept, "the copy's -wal was folded in");
    }

    /// A locked phone is unlocked; any other refusal is a failure.
    #[test]
    fn a_locked_phone_is_told_apart_from_a_failure() {
        assert_eq!(refusal("x", IdeviceError::PasswordProtected), Need::Unlock);
        assert_eq!(refusal("x", IdeviceError::DeviceLocked), Need::Unlock);
        assert!(matches!(
            refusal("cannot read", IdeviceError::UserDeniedPairing),
            Need::Failed { .. }
        ));
    }

    #[test]
    fn photos_dates_each_file_where_it_was_taken() {
        let dir = std::env::temp_dir().join(format!("rollport-dates-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let (known, available) = read_photos(&photos_sqlite(&dir)).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(!available);

        let at = |text: &str, kind, edited| Known::Taken {
            hidden: false,
            favorite: false,
            taken: Some(chrono::DateTime::parse_from_rfc3339(text).unwrap()),
            kind,
            edited,
        };

        // 810000000 seconds after 2001-01-01 is 2026-09-02 00:00:00 UTC.
        assert_eq!(
            known["/DCIM/100APPLE/IMG_0001.HEIC"],
            at("2026-09-02T09:00:00+09:00", Some(Kind::LivePhoto), false)
        );
        assert_eq!(
            known["/DCIM/100APPLE/IMG_0002.JPG"],
            at("2018-09-30T12:33:20+01:00", None, true)
        );
        assert!(matches!(
            known["/DCIM/100APPLE/IMG_0003.PNG"],
            Known::Taken {
                kind: Some(Kind::Screenshot),
                ..
            }
        ));
        assert!(matches!(
            known["/DCIM/100APPLE/IMG_0008.MP4"],
            Known::Taken {
                kind: Some(Kind::ScreenRecording),
                ..
            }
        ));
        assert_eq!(known["/DCIM/100APPLE/IMG_0004.HEIC"], Known::Unshown);
        // A burst: the picked frame, and one that was not.
        assert!(matches!(
            known["/DCIM/100APPLE/IMG_0006.HEIC"],
            Known::Taken { .. }
        ));
        assert_eq!(known["/DCIM/100APPLE/IMG_0007.HEIC"], Known::Unshown);
        // No zone: the same instant, in this machine's zone.
        let Known::Taken {
            taken: Some(no_zone),
            ..
        } = known["/DCIM/100APPLE/IMG_0003.PNG"]
        else {
            panic!("a photo with no zone is still dated")
        };
        assert_eq!(no_zone.timestamp(), 810_000_000 + APPLE_EPOCH);
        // Only what is in /DCIM.
        assert_eq!(known.len(), 7);
    }

    /// Before iOS 14 the table was ZGENERICASSET, and an old database lacks
    /// columns a new one has. What it has is still read.
    /// Read as empty, a missing Hidden column would import every hidden photo
    /// into a folder that leaves them on the iPhone.
    #[test]
    fn photos_without_a_hidden_column_is_not_read() {
        let dir =
            std::env::temp_dir().join(format!("rollport-unhidden-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Photos.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE ZGENERICASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                     ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP);
                 INSERT INTO ZGENERICASSET VALUES
                     (1, 'DCIM/100APPLE', 'IMG_0001.HEIC', 810000000);",
            )
            .unwrap();

        let read = read_photos(&path);
        let _ = fs::remove_dir_all(&dir);
        assert!(read.is_err());
    }

    #[test]
    fn an_older_iphones_photos_still_dates_its_files() {
        let dir = std::env::temp_dir().join(format!("rollport-old-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Photos.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE ZGENERICASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                     ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP, ZKINDSUBTYPE INTEGER,
                     ZHASADJUSTMENTS INTEGER);
                 INSERT INTO ZGENERICASSET VALUES
                     (1, 'DCIM/100APPLE', 'IMG_0001.PNG', 810000000, 10, 1);
                 ALTER TABLE ZGENERICASSET ADD COLUMN ZHIDDEN INTEGER;",
            )
            .unwrap();

        let (known, available) = read_photos(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(!available);

        let Known::Taken {
            taken: Some(taken),
            kind,
            edited,
            ..
        } = known["/DCIM/100APPLE/IMG_0001.PNG"]
        else {
            panic!("an old database still dates its photos")
        };
        assert_eq!(taken.timestamp(), 810_000_000 + APPLE_EPOCH);
        assert_eq!(kind, Some(Kind::Screenshot));
        assert!(edited);
    }

    /// With iCloud Photos, the originals of photos from other devices that
    /// the phone keeps sit in iCloud's store, named by an id.
    #[test]
    fn icloud_originals_kept_on_the_phone_are_read_with_their_names() {
        let dir = std::env::temp_dir().join(format!("rollport-cpl-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Photos.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                     ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP, ZCLOUDLOCALSTATE INTEGER);
                 CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY,
                     ZASSET INTEGER, ZORIGINALFILENAME VARCHAR);
                 INSERT INTO ZASSET VALUES
                     (1, 'PhotoData/CPLAssets/group7', 'A1B2.JPG', 810000000, 1),
                     (2, 'CPLAssets/group3', 'C3D4.HEIC', 810000000, 1),
                     (3, 'PhotoData/CPLAssets/group7', 'E5F6.JPG', 810000000, 0),
                     (4, 'PhotoData/Sync/100SYNCD', 'IMG_0001.JPG', 810000000, 1);
                 INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES
                     (1, 1, 'IMG_1234.JPG'), (2, 2, NULL);
                 ALTER TABLE ZASSET ADD COLUMN ZHIDDEN INTEGER;",
            )
            .unwrap();

        let (known, _) = read_photos(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let name = |path: &str| match &known[path] {
            Known::Kept { name, .. } => name.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(name("/PhotoData/CPLAssets/group7/A1B2.JPG"), "IMG_1234.JPG");
        assert_eq!(name("/PhotoData/CPLAssets/group3/C3D4.HEIC"), "C3D4.HEIC");
        // One only in iCloud, and photos synced from a computer, stay out.
        assert_eq!(known.len(), 2);
    }

    /// An original from a Mac or an app can have a name no Windows folder
    /// holds. It is imported under the nearest name that works; before, the
    /// import ended at it, every time, with every original after it.
    #[test]
    fn an_original_with_a_name_no_folder_holds_gets_one_that_works() {
        let dir = std::env::temp_dir().join(format!("rollport-names-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Photos.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                     ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP, ZCLOUDLOCALSTATE INTEGER);
                 CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY,
                     ZASSET INTEGER, ZORIGINALFILENAME VARCHAR);
                 INSERT INTO ZASSET VALUES
                     (1, 'PhotoData/CPLAssets/group1', 'A1.JPG', 810000000, 1),
                     (2, 'PhotoData/CPLAssets/group1', 'B2.JPG', 810000000, 1),
                     (3, 'PhotoData/CPLAssets/group1', 'C3.JPG', 810000000, 1),
                     (4, 'PhotoData/CPLAssets/group1', 'D4.JPG', 810000000, 1);
                 INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES
                     (1, 1, 'what?.jpg'), (2, 2, '2024:05:01 party.jpg'),
                     (3, 3, '../../outside.jpg'), (4, 4, '...');
                 ALTER TABLE ZASSET ADD COLUMN ZHIDDEN INTEGER;",
            )
            .unwrap();

        let (known, _) = read_photos(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let name = |path: &str| match &known[path] {
            Known::Kept { name, .. } => name.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(name("/PhotoData/CPLAssets/group1/A1.JPG"), "what_.jpg");
        assert_eq!(
            name("/PhotoData/CPLAssets/group1/B2.JPG"),
            "2024_05_01 party.jpg"
        );
        // Never a way out of the folder, and never a folder of its own.
        assert_eq!(
            name("/PhotoData/CPLAssets/group1/C3.JPG"),
            ".._.._outside.jpg"
        );
        // Nothing left of it: the name Photos gave the file.
        assert_eq!(name("/PhotoData/CPLAssets/group1/D4.JPG"), "D4.JPG");
    }

    /// A name too long for the disk is that file's trouble, found when the
    /// file is claimed, and not worth another try.
    #[test]
    #[cfg(unix)]
    fn a_name_too_long_for_the_disk_leaves_one_file() {
        let dir = std::env::temp_dir().join(format!("rollport-longname-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let long = dir.join(format!("{}.jpg", "x".repeat(300)));
        let claimed = claim(long);
        let _ = fs::remove_dir_all(&dir);

        assert!(matches!(claimed, Err(Failed::Name)), "{claimed:?}");
        assert!(!worth_again(&Err(Failed::Name)));
    }

    /// A long original's name, cut by the layout, is one the disk takes, and
    /// so is the `_1` a second file of that name gets.
    #[test]
    fn a_long_name_cut_to_fit_lands_on_the_disk() {
        let dir = std::env::temp_dir().join(format!("rollport-fitname-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let name = format!("{}.jpg", "é".repeat(300));
        let target = dir.join(render(
            "{taken:%Y-%m-%d}_{name}",
            &name,
            when("2026-09-02 15:04:11"),
        ));
        let first = claim(target.clone());
        let second = claim(target);
        let _ = fs::remove_dir_all(&dir);

        assert!(first.is_ok(), "{first:?}");
        assert!(second.is_ok_and(|path| path.to_string_lossy().ends_with("_1.jpg")));
    }

    #[test]
    fn an_edit_is_named_as_apple_names_an_edited_copy() {
        assert_eq!(
            edited_name("IMG_2739.PNG", "a/FullSizeRender.jpg"),
            "IMG_E2739.JPG"
        );
        assert_eq!(
            edited_name("IMG_2917.MOV", "a/FullSizeRender.mov"),
            "IMG_E2917.MOV"
        );
        assert_eq!(
            edited_name("DSC0001.HEIC", "a/FullSizeRender.heic"),
            "DSC0001_E.HEIC"
        );
    }

    /// Only a Live Photo's own clip shares its favorite flag. Another
    /// folder or a movie with its own Photos record is a separate choice.
    #[test]
    fn favorites_follow_their_photo_and_clip() {
        let dir = std::env::temp_dir().join(format!("rollport-favorites-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = photos_sqlite(&dir);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "ALTER TABLE ZASSET ADD COLUMN ZFAVORITE INTEGER;
             ALTER TABLE ZASSET ADD COLUMN ZCLOUDLOCALSTATE INTEGER;
             UPDATE ZASSET SET ZFAVORITE = 1 WHERE Z_PK IN (1, 2, 4, 5, 7);
             UPDATE ZASSET SET ZHIDDEN = 1 WHERE Z_PK = 2;
             UPDATE ZASSET SET ZCLOUDLOCALSTATE = 1 WHERE Z_PK = 5;
             INSERT INTO ZASSET (ZDIRECTORY, ZFILENAME, ZFAVORITE)
                 VALUES ('DCIM/100APPLE', 'IMG_0002.MOV', 0);",
        )
        .unwrap();
        let (known, available) = read_photos(&path).unwrap();
        drop(db);
        let _ = fs::remove_dir_all(&dir);
        assert!(available);
        assert!(matches!(
            known["/PhotoData/CPLAssets/IMG_0005.HEIC"],
            Known::Kept { favorite: true, .. }
        ));
        assert!(matches!(
            known["/DCIM/100APPLE/IMG_0002.JPG"],
            Known::Taken {
                edited: true,
                hidden: true,
                favorite: true,
                ..
            }
        ));
        assert_eq!(known["/DCIM/100APPLE/IMG_0004.HEIC"], Known::Unshown);
        assert_eq!(known["/DCIM/100APPLE/IMG_0007.HEIC"], Known::Unshown);

        let file = |path| Media::at(path, "2026-11-02 10:00:00");
        let mut media = vec![
            file("/DCIM/100APPLE/IMG_0001.HEIC"),
            file("/DCIM/100APPLE/IMG_0001.MOV"),
            file("/DCIM/100APPLE/IMG_0001.MP4"),
            file("/DCIM/101APPLE/IMG_0001.MOV"),
            file("/DCIM/100APPLE/IMG_0002.JPG"),
            file("/DCIM/100APPLE/IMG_0002.MOV"),
            file("/DCIM/100APPLE/IMG_0003.PNG"),
        ];
        settle(&mut media, &known);
        mark_live_videos(&mut media, Some(&known));
        assert_eq!(
            media
                .iter()
                .filter(|file| file.favorite)
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            [
                "/DCIM/100APPLE/IMG_0001.HEIC",
                "/DCIM/100APPLE/IMG_0001.MOV",
                "/DCIM/100APPLE/IMG_0002.JPG",
            ]
        );
    }

    /// An unreadable favorite flag leaves ordinary imports and Hidden intact.
    #[test]
    fn a_bad_favorite_flag_disables_only_the_filter() {
        let dir =
            std::env::temp_dir().join(format!("rollport-bad-favorite-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = photos_sqlite(&dir);
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "ALTER TABLE ZASSET ADD COLUMN ZFAVORITE INTEGER;
                 UPDATE ZASSET SET ZFAVORITE = 'unknown', ZHIDDEN = 1 WHERE Z_PK = 1;",
            )
            .unwrap();
        let (known, available) = read_photos(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(!available);
        assert!(matches!(
            known["/DCIM/100APPLE/IMG_0001.HEIC"],
            Known::Taken {
                favorite: false,
                hidden: true,
                taken: Some(_),
                ..
            }
        ));
    }

    /// The Hidden album is a column of its own. A photo there is kept, not
    /// deleted, so it is still part of the camera roll; its Live Photo clip,
    /// which has no row, is hidden with it.
    #[test]
    fn photos_says_which_files_are_in_the_hidden_album() {
        let dir = std::env::temp_dir().join(format!("rollport-hidden-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Photos.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY VARCHAR,
                     ZFILENAME VARCHAR, ZDATECREATED TIMESTAMP, ZHIDDEN INTEGER,
                     ZCLOUDLOCALSTATE INTEGER);
                 INSERT INTO ZASSET VALUES
                     (1, 'DCIM/100APPLE', 'IMG_0001.HEIC', NULL, 1, 0),
                     (2, 'DCIM/100APPLE', 'IMG_0002.HEIC', 810000000, 0, 0),
                     (3, 'DCIM/100APPLE', 'IMG_0003.HEIC', 810000000, NULL, 0),
                     (4, 'PhotoData/CPLAssets/group1', 'A1.JPG', NULL, 1, 1);",
            )
            .unwrap();

        let (known, _) = read_photos(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let hidden = |path: &str| match &known[path] {
            Known::Taken { hidden, .. } | Known::Kept { hidden, .. } => *hidden,
            Known::Unshown => panic!("{path} is shown"),
        };
        assert!(hidden("/DCIM/100APPLE/IMG_0001.HEIC"));
        assert!(!hidden("/DCIM/100APPLE/IMG_0002.HEIC"));
        assert!(!hidden("/DCIM/100APPLE/IMG_0003.HEIC"));
        assert!(hidden("/PhotoData/CPLAssets/group1/A1.JPG"));

        let file = |path: &str| Media::at(path, "2026-11-02 10:00:00");
        let mut media = vec![
            file("/DCIM/100APPLE/IMG_0001.HEIC"),
            file("/DCIM/100APPLE/IMG_0001.MOV"),
            file("/DCIM/100APPLE/IMG_0002.HEIC"),
            file("/DCIM/100APPLE/IMG_0002.MOV"),
        ];
        settle(&mut media, &known);
        assert_eq!(media[0].taken, file("/DCIM/100APPLE/IMG_0001.HEIC").taken);
        assert!(!crate::state::Takes::EVERYTHING.takes(&media[0]));

        let hidden: Vec<&str> = media
            .iter()
            .filter(|file| file.hidden)
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            hidden,
            [
                "/DCIM/100APPLE/IMG_0001.HEIC",
                "/DCIM/100APPLE/IMG_0001.MOV"
            ]
        );
    }

    #[test]
    fn settling_dates_by_photos_and_leaves_out_recently_deleted() {
        let file = |path: &str| Media::at(path, "2026-11-02 10:00:00");
        let mut media = vec![
            file("/DCIM/100APPLE/IMG_0001.HEIC"),
            file("/DCIM/100APPLE/IMG_0001.MOV"),
            file("/DCIM/100APPLE/IMG_0004.HEIC"),
            file("/DCIM/100APPLE/IMG_0004.MOV"),
            // Not finished yet: Photos names the photo it will become.
            file("/DCIM/100APPLE/IMG_0005D.HEIC"),
            file("/DCIM/100APPLE/IMG_0005.MOV"),
            file("/DCIM/100APPLE/IMG_0009.JPG"),
            // A D of its own, with no finished photo to wait for.
            file("/DCIM/100APPLE/IMG_0010D.JPG"),
        ];
        let taken = chrono::DateTime::parse_from_rfc3339("2024-05-01T08:00:00+02:00").unwrap();
        let known = HashMap::from([
            (
                "/DCIM/100APPLE/IMG_0001.HEIC".to_string(),
                Known::Taken {
                    hidden: false,
                    favorite: false,
                    taken: Some(taken),
                    kind: None,
                    edited: false,
                },
            ),
            ("/DCIM/100APPLE/IMG_0004.HEIC".to_string(), Known::Unshown),
            (
                "/DCIM/100APPLE/IMG_0005.HEIC".to_string(),
                Known::Taken {
                    hidden: false,
                    favorite: false,
                    taken: Some(taken),
                    kind: None,
                    edited: false,
                },
            ),
        ]);

        settle(&mut media, &known);
        mark_live_videos(&mut media, Some(&known));

        let dated: Vec<(&str, String)> = media
            .iter()
            .map(|file| (file.path.as_str(), file.taken.to_rfc3339()))
            .collect();
        assert_eq!(
            dated,
            [
                ("/DCIM/100APPLE/IMG_0001.HEIC", taken.to_rfc3339()),
                // The clip of a Live Photo takes its still's time.
                ("/DCIM/100APPLE/IMG_0001.MOV", taken.to_rfc3339()),
                // Photos has no row for it: when it was written.
                (
                    "/DCIM/100APPLE/IMG_0009.JPG",
                    here(when("2026-11-02 10:00:00")).to_rfc3339()
                ),
                (
                    "/DCIM/100APPLE/IMG_0010D.JPG",
                    here(when("2026-11-02 10:00:00")).to_rfc3339()
                ),
            ]
        );
    }

    /// Against the phone on the cable: Photos' record is read, and a file
    /// written on the phone long after it was taken lands in the year and
    /// month it was taken, with that date on disk.
    /// `cargo test --lib real_phone -- --ignored --nocapture`
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "needs a trusted iPhone on the cable"]
    async fn real_phone() {
        let addr = UsbmuxdAddr::from_env_var().unwrap();
        let udid = addr
            .connect(0)
            .await
            .unwrap()
            .get_devices()
            .await
            .unwrap()
            .into_iter()
            .find(|device| device.connection_type == Connection::Usb)
            .expect("an iPhone on the cable")
            .udid;

        let started = Instant::now();
        let (known, _) = photos(&udid, 0, &|| true, &mut Pulled::default())
            .await
            .unwrap();
        let unshown = known.values().filter(|k| **k == Known::Unshown).count();
        eprintln!(
            "Photos.sqlite: {} files, {unshown} not shown (Recently Deleted or burst frames), {:.1}s",
            known.len(),
            started.elapsed().as_secs_f64()
        );
        assert!(known.len() > unshown);
        let mut kinds = HashMap::new();
        for known in known.values() {
            if let Known::Taken {
                kind: Some(kind), ..
            } = known
            {
                *kinds.entry(format!("{kind:?}")).or_insert(0) += 1;
            }
        }
        eprintln!("kinds Photos names: {kinds:?}");

        let mut afc = files_of(&udid).await.unwrap();

        // A copy nobody waits for stops, and leaves the connection usable.
        let scratch =
            std::env::temp_dir().join(format!("rollport-unwanted-{}", std::process::id()));
        let stopped = pull(&mut afc, "/PhotoData/Photos.sqlite", &scratch, &|| false).await;
        let _ = fs::remove_file(&scratch);
        assert!(stopped.is_err());

        let mut late = None;
        for (path, known) in &known {
            let Known::Taken {
                taken: Some(taken), ..
            } = known
            else {
                continue;
            };
            let info = afc.get_file_info(path).await.unwrap();
            if (info.modified - taken.naive_utc()).num_days() > 30 {
                late = Some(Media {
                    hidden: false,
                    favorite: false,
                    name: name_of(path).into(),
                    path: path.clone(),
                    size: info.size as u64,
                    mtime: info.modified,
                    taken: *taken,
                    kind: Kind::Photo,
                });
                break;
            }
        }
        let file = late.expect("a file written more than 30 days after it was taken");
        eprintln!("{} written {} taken {}", file.path, file.mtime, file.taken);

        let dir = std::env::temp_dir().join(format!("rollport-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let layout = "{mtime:%Y}/{mtime:%m}/{name}";
        let copied = copy(
            &mut afc,
            &file,
            &Job::new("", &dir, layout, Vec::new(), Arc::default()),
        )
        .await;
        assert!(matches!(copied, Ok(Copied::Fetched)), "{copied:?}");

        let target = dir.join(render(layout, &file.name, file.taken.naive_local()));
        let on_disk = fs::metadata(&target).unwrap().modified().unwrap();
        eprintln!("landed at {}", target.display());
        assert_eq!(on_disk, SystemTime::from(file.taken));

        // Copied again, it is recognised as already there.
        let again = copy(
            &mut afc,
            &file,
            &Job::new("", &dir, layout, Vec::new(), Arc::default()),
        )
        .await;
        assert!(matches!(again, Ok(Copied::Already)));

        // A folder 0.1.0 filled: the file under the name and date of when it
        // was written on the phone. Its own bytes, because only the same
        // bytes count as already there.
        let bytes = fs::read(&target).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let before = dir.join(render(layout, &file.name, here(file.mtime).naive_local()));
        fs::create_dir_all(before.parent().unwrap()).unwrap();
        fs::write(&before, bytes).unwrap();
        stamp(&before, file.mtime.and_utc().fixed_offset()).unwrap();
        let filled = copy(
            &mut afc,
            &file,
            &Job::new("", &dir, layout, Vec::new(), Arc::default()),
        )
        .await;
        eprintln!("0.1.0 named it {}", before.display());
        assert!(matches!(filled, Ok(Copied::Already)), "{filled:?}");
        assert!(!target.exists());

        // An edited photo: its render comes beside it, named as Apple names
        // an edited copy, and dated with the original.
        let (path, taken) = known
            .iter()
            .find_map(|(path, known)| match known {
                Known::Taken {
                    taken: Some(taken),
                    edited: true,
                    ..
                } => Some((path.clone(), *taken)),
                _ => None,
            })
            .expect("an edited photo on this iPhone");
        let info = afc.get_file_info(&path).await.unwrap();
        let original = Media {
            hidden: false,
            favorite: false,
            kind: Kind::of(&path),
            name: name_of(&path).into(),
            path,
            size: info.size as u64,
            mtime: info.modified,
            taken,
        };
        let found = edits(&mut afc, &original).await.unwrap();
        let edit = found.first().expect("its render");
        let copied = copy(
            &mut afc,
            edit,
            &Job::new("", &dir, layout, Vec::new(), Arc::default()),
        )
        .await;
        assert!(matches!(copied, Ok(Copied::Fetched)), "{copied:?}");
        let landed = dir.join(render(layout, &edit.name, taken.naive_local()));
        eprintln!("{} edited, landed at {}", original.path, landed.display());
        assert_eq!(
            fs::metadata(&landed).unwrap().modified().unwrap(),
            SystemTime::from(taken)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_on_disk_is_a_candidate_by_size_and_either_time() {
        let dir = std::env::temp_dir().join(format!("rollport-holds-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("IMG_0001.HEIC");
        fs::write(&path, [0; 42]).unwrap();

        let file = Media {
            hidden: false,
            favorite: false,
            path: "/DCIM/100APPLE/IMG_0001.HEIC".into(),
            name: "IMG_0001.HEIC".into(),
            size: 42,
            mtime: when("2026-11-02 10:00:00"),
            // Before 1970: a date somebody set in Photos.
            taken: chrono::DateTime::parse_from_rfc3339("1965-05-01T08:00:00+01:00").unwrap(),
            kind: Kind::Photo,
        };
        let dated = |at: chrono::DateTime<chrono::FixedOffset>| {
            stamp(&path, at).unwrap();
            may_hold(&path, &file)
        };

        assert!(dated(file.taken));
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::MetadataExt;
            let meta = fs::metadata(&path).unwrap();
            assert_eq!(meta.st_birthtime(), file.taken.timestamp());
        }
        assert!(dated(file.mtime.and_utc().fixed_offset()));
        assert!(!dated(file.taken + chrono::Duration::seconds(2)));

        // FAT32 keeps 10:00:01 as 10:00:00.
        let odd = Media {
            mtime: when("2026-11-02 10:00:01"),
            ..file.clone()
        };
        stamp(&path, file.mtime.and_utc().fixed_offset()).unwrap();
        assert!(may_hold(&path, &odd));
        // Windows keeps it as 10:00:02.
        stamp(
            &path,
            (file.mtime + chrono::Duration::seconds(2))
                .and_utc()
                .fixed_offset(),
        )
        .unwrap();
        assert!(may_hold(&path, &odd));

        let _ = fs::remove_dir_all(&dir);
    }

    fn tallied(name: &str, kind: Kind) -> Media {
        Media {
            kind,
            ..Media::at(&format!("/DCIM/100APPLE/{name}"), "2026-11-02 10:00:00")
        }
    }

    /// Each outcome counts once: what lands is recorded, a full disk and a
    /// stop are not failures, and a broken folder ends the run.
    #[test]
    fn each_outcome_of_a_copy_counts_as_it_should() {
        let files = [
            tallied("IMG_0001.HEIC", Kind::LivePhoto),
            tallied("IMG_0001.MOV", Kind::LiveVideo),
            tallied("IMG_0002.HEIC", Kind::Photo),
            tallied("IMG_0003.HEIC", Kind::Photo),
            tallied("IMG_0004.HEIC", Kind::Photo),
            tallied("IMG_0005.HEIC", Kind::Photo),
        ];
        let mut tally = Tally::new(&files);
        assert_eq!(tally.items, 5);
        let recorded = std::cell::RefCell::new(Vec::new());
        let record = |file: &Media| {
            recorded.borrow_mut().push(file.name.clone());
            Ok(())
        };

        assert!(!tally.land(&files[0], Ok(Copied::Fetched), false, record));
        assert_eq!(
            tally.latest.as_ref().map(|print| print.path.as_str()),
            Some("/DCIM/100APPLE/IMG_0001.HEIC")
        );
        // A clip lands, but its still stands for it on the prints.
        assert!(!tally.land(
            &files[1],
            Ok(Copied::Undated("refused".into())),
            false,
            record
        ));
        assert_eq!(
            tally.latest.as_ref().map(|print| print.path.as_str()),
            Some("/DCIM/100APPLE/IMG_0001.HEIC")
        );
        assert_eq!(tally.progress(0, None).done, 1);

        assert!(!tally.land(&files[2], Ok(Copied::Already), false, record));
        assert!(!tally.land(&files[3], Err(Failed::Full), false, record));
        assert!(tally.full);
        assert!(!tally.land(
            &files[4],
            Err(Failed::File("timed out".into())),
            false,
            record
        ));
        assert!(!tally.land(&files[5], Err(Failed::Stopped), true, record));
        assert!(tally.files_left.is_empty());
        assert_eq!(
            *recorded.borrow(),
            ["IMG_0001.HEIC", "IMG_0001.MOV", "IMG_0002.HEIC"]
        );

        let report = tally.report("a", 1, true);
        assert_eq!(report.imported, 1);
        assert!(matches!(report.end, End::Full));
        let trouble = report.trouble.expect("the file that timed out");
        assert_eq!(
            trouble.0,
            vec![("IMG_0004.HEIC".into(), "timed out".into())]
        );

        // A folder that will not take a file, or its record, ends the run.
        let mut broken = Tally::new(&files);
        assert!(broken.land(
            &files[0],
            Err(Failed::Folder("read-only".into())),
            false,
            |_| Ok(())
        ));
        assert_eq!(broken.fatal.as_deref(), Some("read-only"));
        let mut unrecorded = Tally::new(&files);
        assert!(
            unrecorded.land(&files[0], Ok(Copied::Fetched), false, |_| Err(
                "disk I/O error".into()
            ))
        );
        assert_eq!(unrecorded.fatal.as_deref(), Some("disk I/O error"));
    }

    #[test]
    // Windows opens a folder as a file only with a flag std does not set.
    #[cfg_attr(windows, ignore)]
    fn an_abandoned_copy_of_photos_goes_and_one_being_made_stays() {
        let dir = |age| {
            let dir = std::env::temp_dir()
                .join(format!("rollport-photos-test-{age}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let file = fs::File::create(dir.join("Photos.sqlite")).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
            fs::File::open(&dir)
                .and_then(|folder| {
                    folder.set_modified(SystemTime::now() - Duration::from_secs(age))
                })
                .unwrap();
            dir
        };
        let (old, fresh) = (dir(3600), dir(5));

        sweep_photos();

        assert!(!old.exists());
        assert!(fresh.exists());
        let _ = fs::remove_dir_all(fresh);
    }

    /// Past 4 GB on a FAT32 drive the write fails, and that is this file's
    /// failure, not the folder's. Needs a FAT32 volume mounted at
    /// ROLLPORT_FAT32, such as a disk image:
    /// `hdiutil create -size 5g -fs "MS-DOS FAT32" -volname FAT -type SPARSE fat`
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "needs a FAT32 volume"]
    async fn a_file_too_large_for_fat32_is_that_files_failure() {
        let path = Path::new(&std::env::var("ROLLPORT_FAT32").unwrap()).join("big.tmp");
        let mut sink = tokio::fs::File::create(&path).await.unwrap();
        let chunk = vec![0u8; CHUNK];

        let written = async {
            for _ in 0..=4096 {
                sink.write_all(&chunk).await?;
            }
            sink.flush().await
        }
        .await
        .on_disk("cannot write the file");

        let _ = fs::remove_file(&path);
        assert!(matches!(written, Err(Failed::TooLarge)), "{written:?}");
    }

    /// A killed run's leftovers go. A copy another window is still writing
    /// stays, and so does a photo whose layout gives it a name like ours.
    #[test]
    fn the_sweep_takes_only_our_abandoned_scratch_files() {
        let dir = std::env::temp_dir().join(format!("rollport-sweep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let make = |age: Duration| {
            let (path, file) = new_scratch(&dir).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
            path
        };
        let dead = make(Duration::from_secs(3600));
        let live = make(Duration::from_secs(5));
        assert_ne!(dead, live);

        let layout = ".rollport-copy-{name}.tmp";
        assert!(crate::state::check_layout(layout).is_ok());
        let photo = dir.join(render(layout, "IMG_0001.HEIC", when("2026-01-01 10:00:00")));
        fs::write(&photo, b"photo").unwrap();
        stamp(&photo, here(when("2026-01-01 10:00:00"))).unwrap();

        sweep(&dir);

        assert!(!dead.exists());
        assert!(live.exists());
        assert!(photo.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_same_size_edit_is_already_copied_only_when_its_bytes_match() {
        let mut buffer = [0; 3];
        assert!(!next_is(&mut b"old".as_slice(), &mut buffer, b"new").await);
        let mut matching = b"new".as_slice();
        assert!(next_is(&mut matching, &mut buffer, b"new").await);
        assert!(next_is(&mut matching, &mut buffer, b"").await);
        assert!(!next_is(&mut b"more".as_slice(), &mut buffer, b"").await);
    }
}
