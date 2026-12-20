mod library;
mod phone;
mod state;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, WebviewWindow,
    async_runtime::{JoinHandle, spawn, spawn_blocking},
};

use library::{Library, read_folder};
use phone::{copy_all, walk, watch};
use state::{
    End, Flow, Folder, FolderFacts, FolderReading, Import, Need, Next, Range, Reading, Report, Run,
    Setting, State, Takes,
};

trait Context<T> {
    fn doing(self, what: &str) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> Context<T> for Result<T, E> {
    fn doing(self, what: &str) -> Result<T, String> {
        self.map_err(|e| format!("{what}: {e}"))
    }
}

/// Where we left off, the folder each phone imports into, how large the
/// window is drawn, and whether to look for updates: all the app itself
/// remembers. Every answer about
/// importing belongs to a folder and lives in its rollport-library.db, so
/// there are no preferences here to grow.
#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
struct Remembered {
    destination: Option<PathBuf>,
    /// By `phone_key`, so the file names no phone.
    folders: HashMap<String, PathBuf>,
    zoom: Option<f64>,
    /// Set when you turn off the look for a newer Rollport as the app opens.
    no_update_check: bool,
}

impl Remembered {
    fn file(app: &AppHandle) -> Option<PathBuf> {
        Some(app.path().app_config_dir().ok()?.join("settings.json"))
    }

    /// Nothing remembered when there is no file yet; an error when there is
    /// one that does not parse.
    fn read(app: &AppHandle) -> Result<Remembered, String> {
        Remembered::file(app).map_or(Ok(Remembered::default()), |file| Remembered::read_at(&file))
    }

    fn read_at(file: &Path) -> Result<Remembered, String> {
        let Ok(bytes) = fs::read(file) else {
            return Ok(Remembered::default());
        };
        serde_json::from_slice(&bytes).doing("cannot read settings.json")
    }

    /// Change what is remembered. One change at a time, each read fresh: a
    /// zoom and a folder chosen at the same moment both stay.
    fn change(app: &AppHandle, change: impl FnOnce(&mut Remembered)) {
        static CHANGING: Mutex<()> = Mutex::new(());
        let _one = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);

        // A file that does not parse may still be put right by hand; saving
        // over it would forget every folder in it.
        match Remembered::read(app) {
            Ok(mut remembered) => {
                change(&mut remembered);
                remembered.save(app);
            }
            Err(reason) => note(app, &format!("{reason}; not changed")),
        }
    }

    /// Written beside and renamed over, so a crash halfway leaves the old
    /// file whole rather than an empty one that forgets every folder.
    fn save(&self, app: &AppHandle) {
        if let Some(file) = Remembered::file(app) {
            self.save_at(&file)
        }
    }

    fn save_at(&self, file: &Path) {
        if let Some(folder) = file.parent() {
            let _ = fs::create_dir_all(folder);
        }

        let Ok(json) = serde_json::to_vec_pretty(self) else {
            return;
        };

        let beside = file.with_extension("json.new");
        if fs::write(&beside, json).is_ok() {
            let _ = fs::rename(&beside, file);
        }
    }
}

struct Current(Mutex<Held>);

/// The state, and the view last sent of it, which equals the state's view
/// but for what `resend` patches in. Only `with` and `resend` change either,
/// so the two never part.
struct Held {
    state: State,
    sent: Option<Flow>,
}

/// Locked. A panic under the lock must not take every later caller with it:
/// each event replaces what it changes whole, so what a poisoned lock guards
/// is still a state the window can be shown.
fn held(app: &AppHandle) -> MutexGuard<'_, Held> {
    app.state::<Current>()
        .inner()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Look at the state without changing it.
pub(crate) fn peek<T>(app: &AppHandle, look: impl FnOnce(&State) -> T) -> T {
    look(&held(app).state)
}

/// Change the state and show the window. The view goes out under the lock, so
/// views arrive in the order they were made. emit must not wait for the main
/// thread: do not enable tauri's `tracing` feature.
fn with<T>(app: &AppHandle, change: impl FnOnce(&mut State) -> T) -> T {
    let mut held = held(app);
    let answer = change(&mut held.state);
    let view = held.state.view();
    held.sent = Some(view.clone());
    let _ = app.emit("flow", view);
    answer
}

/// A change to one part of the state, sent as the last view with that part
/// patched in, rather than the whole camera roll counted again: the copy's
/// progress five times a second, and a download's percent.
fn resend(app: &AppHandle, change: impl FnOnce(&mut State), patch: impl FnOnce(&State, &mut Flow)) {
    let mut held = held(app);
    let Held { state, sent } = &mut *held;
    change(state);
    let view = match sent {
        Some(view) => {
            patch(state, view);
            view.clone()
        }
        None => sent.insert(state.view()).clone(),
    };
    let _ = app.emit("flow", view);
}

/// How far the copy has got. Progress changes nothing but the run.
pub(crate) fn progressed(app: &AppHandle, progress: state::Progress) {
    resend(app, |state| state.progress(progress), State::patch_run);
}

/// Run a task; a panic becomes that task's failure.
async fn guarded<T, E: From<String>>(task: JoinHandle<Result<T, E>>) -> Result<T, E> {
    match task.await {
        Ok(outcome) => outcome,
        Err(tauri::Error::JoinError(e)) if e.is_panic() => {
            Err(format!("stopped unexpectedly: {}", said(e.into_panic())).into())
        }
        Err(e) => Err(e.to_string().into()),
    }
}

/// What a panic said, when it said it in words.
fn said(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// Open a folder the person chose: say so at once, remember it, and read it
/// without the lock.
fn choose_folder(app: &AppHandle, path: PathBuf) {
    let next = with(app, |state| state.choose_destination(path));
    remember(app);
    follow(app, next)
}

/// Remember the folder in use and the folder of each phone, as the state has
/// them now. Taken inside the change, so two saves land in the order made.
fn remember(app: &AppHandle) {
    Remembered::change(app, |remembered| {
        peek(app, |state| {
            if let Some(path) = state.folder.path() {
                remembered.destination = Some(path.to_path_buf());
            }
            remembered.folders = state.folders.clone();
        })
    });
}

/// Start what a change asks for: the camera roll to read, and the folder of a
/// phone just taken.
fn follow(app: &AppHandle, Next { reading, folder }: Next) {
    if let Some(folder) = folder {
        spawn(read(app.clone(), folder));
    }

    read_roll(app, reading)
}

/// Read a folder, and land what it says if we are still on it.
async fn read(app: AppHandle, reading: FolderReading) {
    // No save in between: the read of a folder that has taken files says
    // what its settings are, and one that saw them before a save would put
    // the old choice back.
    let _saving = SAVING.lock().await;
    let read = facts(&app, &reading.0).await;
    with(&app, |state| state.folder_read(reading, read))
}

/// What a folder holds, read without the lock. A panic is a broken folder,
/// not one that stays "Opening" for ever; so is a network folder whose server
/// has gone, which would otherwise hold a finished copy in Copying, refusing
/// everything.
async fn facts(app: &AppHandle, path: &Path) -> Result<FolderFacts, String> {
    let read = {
        let path = path.to_path_buf();
        tokio::time::timeout(
            FOLDER_ANSWERS,
            guarded(spawn_blocking(move || read_folder(&path))),
        )
        .await
        .unwrap_or_else(|_| Err("the folder stopped responding".into()))
    };
    if let Err(reason) = &read {
        note(app, &format!("cannot read {}: {reason}", path.display()));
    }
    read
}

/// Ample for a library on a slow network drive.
const FOLDER_ANSWERS: std::time::Duration = std::time::Duration::from_secs(30);

/// Read a phone's camera roll, and again every few seconds while it fails:
/// a locked phone answers lockdown but not its own files, and unlocking it
/// says nothing to usbmuxd. It stops once nobody waits for this ticket.
fn read_roll(app: &AppHandle, reading: Option<Reading>) {
    let Some((udid, ticket)) = reading else {
        return;
    };

    let app = app.clone();

    spawn(async move {
        loop {
            let walked = guarded(spawn({
                let (app, udid) = (app.clone(), udid.clone());
                async move { walk(&app, &udid, ticket).await }
            }))
            .await;

            let failed = walked.as_ref().err().cloned();
            if !with(&app, |state| state.roll_read(ticket, walked)) {
                return;
            }
            if let Some(reason) = failed {
                note(&app, &format!("cannot read the camera roll: {reason}"));
            }

            tokio::time::sleep(LOOK_AGAIN).await;

            if !peek(&app, |state| state.reads(ticket)) {
                return;
            }
        }
    });
}

/// How long a phone gets to be unlocked before we ask it again.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(3);

#[tauri::command]
async fn start_import(app: AppHandle) {
    // An import takes the settings a save in flight is about to change.
    let saving = SAVING.lock().await;
    let import = with(&app, |state| state.start_import());
    drop(saving);

    let Some(Import {
        udid,
        path,
        settings,
        media,
        cancel,
        about,
    }) = import
    else {
        return;
    };

    // The phone imports into this folder from now on.
    remember(&app);

    note(
        &app,
        &format!("importing {} files into {}", media.len(), path.display()),
    );

    // Guarded, so a panic ends the run as a failure. Otherwise the run stays
    // copying for ever, everything is refused, and Stop reaches nothing.
    let run = guarded(spawn({
        let (app, path, udid) = (app.clone(), path.clone(), udid.clone());
        async move { copy_all(&app, &udid, &path, media, settings, &cancel).await }
    }))
    .await;

    // Before a file moved: the phone would not talk, another import holds the
    // folder, or rollport-library.db would not open. A phone that needs a tap
    // or its passcode says so as it would before an import.
    let report = match run {
        Ok(report) => report,
        Err(need @ (Need::Unlock | Need::Trust | Need::Replug)) => {
            note(&app, &format!("import refused: {need}"));
            let next = with(&app, State::refused);
            return follow(&app, next);
        }
        Err(Need::Failed { reason }) => Report::ended(&udid, End::Failed { reason }),
    };

    // The folder is a library now, or holds more than it did, and it is the
    // one that knows how much room is left. Landed with the report, so the
    // report never shows beside the old count.
    let read = facts(&app, &path).await;
    let next = with(&app, |state| state.copied(report, &about, &path, read));
    if let Some(Run::Finished(report)) = peek(&app, |state| state.run.clone()) {
        note(&app, &format!("import finished\n{}", report.details));
    }

    follow(&app, next)
}

/// One line in the log, for whoever looks into a problem later: the window
/// shows what matters now, and the Windows build has no console. Kept small:
/// past a megabyte the log starts again and the last one is kept beside it.
/// A line that repeats the one before is said once: a locked phone fails
/// every few seconds for as long as it stays locked.
fn note(app: &AppHandle, line: &str) {
    use std::io::Write;

    // One writer at a time, so two never rotate at once or mix their lines.
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if *last == line {
        return;
    }
    line.clone_into(&mut last);

    let Ok(dir) = app.path().app_log_dir() else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("rollport.log");

    if fs::metadata(&path).is_ok_and(|meta| meta.len() > 1_000_000) {
        let _ = fs::rename(&path, dir.join("rollport.old.log"));
    }

    if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = log.write_all(format!("{now} {line}\n").as_bytes());
    }
}

/// Stop the copy at the next chunk of each file it is on.
#[tauri::command]
async fn cancel_import(app: AppHandle) {
    peek(&app, State::stop)
}

#[tauri::command]
async fn flow(app: AppHandle) -> Flow {
    peek(&app, State::view)
}

/// Commit the pick: the highlighted row becomes the device we import from.
#[tauri::command]
async fn choose_device(udid: String, app: AppHandle) {
    let next = with(&app, |state| state.choose_device(udid));
    follow(&app, next)
}

/// A folder picked in the panel or dropped on the window. Before a folder is
/// in use it only fills the setup screen, and Use this folder takes it; once
/// one is, there is no second step, so the pick takes it at once.
fn pick(app: &AppHandle, path: PathBuf) {
    if !with(app, |state| state.offer_destination(path.clone())) {
        choose_folder(app, path)
    }
}

/// Ask for the folder to import into.
#[tauri::command]
async fn choose_destination(app: AppHandle) {
    if let Some(folder) = rfd::AsyncFileDialog::new()
        .set_title("Choose where photos go")
        .pick_folder()
        .await
    {
        pick(&app, folder.path().to_path_buf())
    }
}

/// Import into the folder on the setup screen, making it first if it is not
/// there yet (the suggested one may not be). Pressing the button is the
/// confirmation.
#[tauri::command]
async fn use_suggested_destination(app: AppHandle) {
    // Copied out first: a guard borrowed in a `let … else` lives to the
    // end of the function, and choose_folder locks again.
    let suggested = peek(&app, |state| match &state.folder {
        Folder::Unset { suggested } => suggested.clone(),
        _ => None,
    });
    let Some(path) = suggested else {
        return;
    };

    // If it cannot be made, opening it says so, as for any missing folder.
    let _ = fs::create_dir_all(&path);
    choose_folder(&app, path)
}

/// Serve `thumb://localhost/<udid><path on the phone>` as that file's
/// thumbnail: two phones have their own IMG_0001. A file with none answers
/// 404, and the window draws a blank print instead.
fn serve_thumbnail(
    app: &AppHandle,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    // convertFileSrc percent-encodes the whole path into one segment.
    let picture =
        percent_encoding::percent_decode_str(request.uri().path().trim_start_matches('/'))
            .decode_utf8_lossy()
            .into_owned();
    let (udid, path) = match picture.split_once('/') {
        Some((udid, rest)) => (udid, format!("/{rest}")),
        None => ("", picture.clone()),
    };
    let udid = peek(app, |state| state.shows(udid, &path)).then(|| udid.to_string());

    spawn(async move {
        let jpeg = match udid {
            Some(udid) => phone::thumbnail(&udid, &path).await.ok(),
            None => None,
        };

        let response = match jpeg {
            // A photo's path names one photo for as long as it is on the
            // phone, so the window asks for it once. A missing one may come
            // when the phone is unlocked, so that answer is never kept.
            Some(jpeg) => tauri::http::Response::builder()
                .header(tauri::http::header::CONTENT_TYPE, "image/jpeg")
                .header(tauri::http::header::CACHE_CONTROL, "private, max-age=3600")
                .body(jpeg),
            None => tauri::http::Response::builder()
                .status(404)
                .header(tauri::http::header::CACHE_CONTROL, "no-store")
                .body(Vec::new()),
        };

        if let Ok(response) = response {
            responder.respond(response)
        }
    });
}

/// Take a folder dragged onto the window. The panel is one way to answer the
/// question of where photos go; a drag is the other, and both end in the same
/// place. Anything that is not a folder is not an answer to it. Heard from the
/// window, not asked for by the page, so no command takes a path from it.
fn dropped(app: &AppHandle, event: &tauri::WindowEvent) {
    if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event
        && let Some(path) = paths.first()
        && path.is_dir()
    {
        pick(app, path.clone())
    }
}

/// The close button, ⌘W and Alt+F4 quit as Quit does: during an import they
/// ask first.
fn closing(window: &tauri::Window, event: &tauri::WindowEvent) {
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        quit(window.app_handle().clone())
    }
}

/// Quit, or ask first when photos are being copied: a run that ends without
/// a word looks like a crash. Only "Quit" quits. Where the question cannot be
/// shown (Linux without zenity) the window stays, and Stop comes first.
fn quit(app: AppHandle) {
    const QUIT: &str = "Quit";
    const KEEP: &str = "Keep importing";

    if !peek(&app, State::copying) {
        return app.exit(0);
    }

    spawn(async move {
        let mut question = rfd::AsyncMessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title("Quit Rollport?")
            .set_description("The import stops. The photos copied so far stay in the folder.")
            .set_buttons(rfd::MessageButtons::OkCancelCustom(
                QUIT.into(),
                KEEP.into(),
            ));
        if let Some(window) = app.get_webview_window("main") {
            question = question.set_parent(&window);
        }

        if question.show().await == rfd::MessageDialogResult::Custom(QUIT.into()) {
            peek(&app, State::stop);
            app.exit(0)
        }
    });
}

/// Show the destination in the file manager.
#[tauri::command]
async fn reveal_destination(app: AppHandle) {
    let Some(destination) = peek(&app, |state| state.folder.path().map(PathBuf::from)) else {
        return;
    };

    open(destination.into_os_string())
}

/// Where the help pages are on the site.
const HELP: &str = "https://artificiadrian.github.io/rollport/help";

/// The site's download page, for a copy that does not update itself.
const DOWNLOAD: &str = "https://artificiadrian.github.io/rollport/download";

#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Page {
    Help,
    Download,
    Troubleshooting,
    #[serde(rename = "apple-devices")]
    AppleDevices,
}

/// Open a help page, or the Store page of Apple Devices, in the browser.
/// `section` is the id of a part of Troubleshooting to open it at.
#[tauri::command]
fn show_help(page: Page, section: Option<String>) {
    // An id is lowercase words joined by hyphens; anything else would change
    // the address rather than name a place on the page.
    let at = section
        .filter(|id| id.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .map(|id| format!("#{id}"))
        .unwrap_or_default();
    open(match page {
        Page::Help => HELP.into(),
        Page::Download => DOWNLOAD.into(),
        Page::Troubleshooting => format!("{HELP}/troubleshooting{at}").into(),
        // The Store page the README and the site link to.
        Page::AppleDevices => "https://apps.microsoft.com/detail/9np83lwlpz9k".into(),
    })
}

/// Hand a folder or a web address to the system, which opens it in the file
/// manager or the browser.
fn open(target: std::ffi::OsString) {
    let opener = match () {
        _ if cfg!(target_os = "macos") => "open",
        _ if cfg!(target_os = "windows") => "explorer",
        _ => "xdg-open",
    };

    // Waited for on a thread of its own: a child nobody waits for stays in
    // the process table until the app quits.
    std::thread::spawn(move || std::process::Command::new(opener).arg(target).status());
}

/// How far back to reach, for this run only.
#[tauri::command]
async fn set_range(range: Range, app: AppHandle) {
    with(&app, |state| state.set_range(range))
}

/// Limit imports to favorites for this session without changing the folder's settings.
#[tauri::command]
async fn set_favorites_only(enabled: bool, app: AppHandle) {
    with(&app, |state| state.set_favorites_only(enabled))
}

/// What this folder takes in, from now on.
#[tauri::command]
async fn set_takes(takes: Takes, app: AppHandle) -> Result<(), String> {
    save_setting(&app, Setting::Takes(takes)).await
}

/// Say what this folder names files, or hear why it cannot.
#[tauri::command]
async fn set_layout(layout: String, app: AppHandle) -> Result<(), String> {
    save_setting(&app, Setting::Layout(layout)).await
}

/// Held while a setting is saved, so an import or a read of the folder never
/// starts from a choice that is half on disk.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Write a setting into the folder's rollport-library.db, then into the state.
/// The window shows a choice only once it is saved.
async fn save_setting(app: &AppHandle, setting: Setting) -> Result<(), String> {
    // The folder the choice was made for, before waiting on another save.
    let destination = peek(app, |state| state.folder.path().map(PathBuf::from));
    let _saving = SAVING.lock().await;
    let Some(path) = peek(app, |state| state.folder_for(&setting))? else {
        return Ok(());
    };
    if Some(&path) != destination.as_ref() {
        return Err("The destination folder changed. Choose the setting again.".into());
    }

    let setting = guarded(spawn_blocking({
        let path = path.clone();
        move || {
            write_setting(&path, &setting)?;
            Ok::<_, String>(setting)
        }
    }))
    .await
    .inspect_err(|reason| {
        note(
            app,
            &format!("cannot save the settings of {}: {reason}", path.display()),
        );
    })?;
    with(app, |state| state.setting_saved(&path, setting));
    Ok(())
}

fn write_setting(path: &Path, setting: &Setting) -> Result<(), String> {
    let Some(library) = Library::open(path)? else {
        // The first import creates the library with the choices in memory.
        return Ok(());
    };

    // An import in another window reads the layout once and names every file
    // with it, so the layout changes only while no import holds the folder.
    let _lock = match setting {
        Setting::Layout(_) => match phone::lock_folder(path)? {
            Some(Some(lock)) => Some(lock),
            None => return Err("Another import is running. Try again when it finishes.".into()),
            Some(None) => {
                return Err(
                    "This drive cannot lock the folder, so Rollport kept the naming as it was."
                        .into(),
                );
            }
        },
        Setting::Takes(_) => None,
    };

    library.write_setting(setting)
}

/// Look at the camera roll and the folder again, after a failure or a photo
/// taken since.
#[tauri::command]
async fn rescan(app: AppHandle) {
    follow(&app, with(&app, |state| state.rescan()))
}

/// The sizes ⌘+ and ⌘− step through. The layout is drawn for 1; smaller has
/// nothing to gain in a window this size.
const ZOOMS: [f64; 6] = [1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Step {
    In,
    Out,
    Actual,
}

/// Draw the page larger or smaller, and the window with it, and remember it.
fn zoom_by(app: &AppHandle, step: Step) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    // From the size shown: one the screen could not hold opens smaller than
    // the one remembered, and a step from that would change nothing.
    let now = *SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let at = ZOOMS.iter().rposition(|zoom| *zoom <= now).unwrap_or(0);

    let next = match step {
        Step::In => ZOOMS[(at + 1).min(ZOOMS.len() - 1)],
        Step::Out => ZOOMS[at.saturating_sub(1)],
        Step::Actual => 1.0,
    };

    let zoom = zoom_to(app, &window, next);
    Remembered::change(app, |remembered| remembered.zoom = Some(zoom));
}

/// The window keeps the page's shape at every size: the page is zoomed and
/// the window grows by the same factor, so the page still fills it exactly.
/// A size the screen cannot hold is drawn at the largest step that fits.
fn zoom_to(app: &AppHandle, window: &WebviewWindow, zoom: f64) -> f64 {
    let Some((width, height)) = app
        .config()
        .app
        .windows
        .first()
        .map(|config| (config.width, config.height))
    else {
        return 1.0;
    };

    let room = window.current_monitor().ok().flatten().map(|monitor| {
        let area = monitor
            .work_area()
            .size
            .to_logical::<f64>(monitor.scale_factor());
        // The title bar is outside the page and does not grow with it.
        let bar = match (window.outer_size(), window.inner_size()) {
            (Ok(outer), Ok(inner)) => {
                f64::from(outer.height.saturating_sub(inner.height)) / monitor.scale_factor()
            }
            _ => 0.0,
        };
        ((area.height - bar) / height).min(area.width / width)
    });

    let zoom = ZOOMS
        .into_iter()
        .rfind(|step| *step <= zoom && room.is_none_or(|room| *step <= room))
        .unwrap_or(1.0);

    let _ = window.set_zoom(zoom);
    let _ = window.set_size(LogicalSize::new(width * zoom, height * zoom));
    *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = zoom;
    zoom
}

/// The zoom the window is drawn at, which the screen may have made smaller
/// than the one remembered. The remembered one stays: a larger screen
/// next time can hold it.
static SHOWN: Mutex<f64> = Mutex::new(1.0);

/// ⌘+, ⌘− and ⌘0 where there is no menu bar to hold them.
#[tauri::command]
fn zoom(app: AppHandle, step: Step) {
    zoom_by(&app, step)
}

/// The system's own menus, with the three sizes added to View where every
/// Mac app keeps them, and the help pages in Help.
#[cfg(target_os = "macos")]
fn menu(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};

    let menu = Menu::default(app)?;

    // The system's Quit ends the app without telling it, so a running import
    // could not ask first. Ours goes through quit().
    if let Some(first) = menu.items()?.first()
        && let Some(rollport) = first.as_submenu()
        && let Some(last) = rollport.items()?.len().checked_sub(1)
    {
        rollport.remove_at(last)?;
        rollport.append(&MenuItem::with_id(
            app,
            "quit",
            "Quit Rollport",
            true,
            Some("CmdOrCtrl+Q"),
        )?)?;
    }

    let view = menu
        .items()?
        .into_iter()
        .filter_map(|item| item.as_submenu().cloned())
        .find(|submenu| submenu.text().is_ok_and(|text| text == "View"));

    if let Some(view) = view {
        view.append_items(&[
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "actual", "Actual Size", true, Some("CmdOrCtrl+0"))?,
            &MenuItem::with_id(app, "in", "Zoom In", true, Some("CmdOrCtrl+="))?,
            &MenuItem::with_id(app, "out", "Zoom Out", true, Some("CmdOrCtrl+-"))?,
        ])?;
    }

    if let Some(help) = menu.get(tauri::menu::HELP_SUBMENU_ID)
        && let Some(help) = help.as_submenu()
    {
        help.append(&MenuItem::with_id(
            app,
            "help",
            "Rollport Help",
            true,
            Some("CmdOrCtrl+Shift+/"),
        )?)?;
    }

    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        let step = match event.id().as_ref() {
            "actual" => Step::Actual,
            "in" => Step::In,
            "out" => Step::Out,
            "help" => return show_help(Page::Help, None),
            "quit" => return quit(app.clone()),
            _ => return,
        };
        zoom_by(app, step)
    });
    Ok(())
}

/// The newer Rollport found, which downloads and installs itself. The state
/// holds only what the window is shown of it.
struct Found(Mutex<Option<tauri_plugin_updater::Update>>);

/// Ask whether a newer Rollport is out, once, as the app opens. Offline, or
/// with no release for this system, nothing changes: the app works the same
/// without it. A dev build is not a release, so it never asks.
async fn check_update(app: AppHandle) {
    use tauri_plugin_updater::UpdaterExt;

    if cfg!(debug_assertions) {
        return;
    }

    match async { app.updater()?.check().await }.await {
        Ok(Some(update)) => {
            // Kept only when the state takes it, so Install installs the
            // version the window names. Found is never locked while the
            // state is waited for.
            with(&app, |state| {
                if state.found(update.version.clone(), updates_itself()) {
                    *app.state::<Found>()
                        .0
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(update);
                }
            })
        }
        Ok(None) => {}
        Err(e) => note(&app, &format!("no update: {e}")),
    }
}

/// Whether this copy can replace itself. The portable Windows program
/// carries the installer's bundle type too, so only the uninstaller the
/// installer writes beside it tells an installed copy apart.
fn updates_itself() -> bool {
    if cfg!(windows) {
        std::env::current_exe()
            .ok()
            .and_then(|program| Some(program.parent()?.join("uninstall.exe")))
            .is_some_and(|uninstaller| uninstaller.exists())
    } else if cfg!(target_os = "macos") {
        // Run from the disk image, or from the read-only copy macOS makes of
        // an app it has not moved yet, it cannot replace itself.
        std::env::current_exe().is_ok_and(|program| {
            let path = program.to_string_lossy();
            !path.starts_with("/Volumes/") && !path.contains("/AppTranslocation/")
        })
    } else {
        tauri::utils::platform::bundle_type().is_some()
    }
}

/// Download the offered Rollport, showing how far it is, then install it and
/// start it. On Windows `install` ends the app itself. A download that fails
/// or stalls can be tried again; an install that fails would fail again, so
/// the download page is offered. Cancel, or an import, ends the download
/// through its ticket.
#[tauri::command]
async fn install_update(app: AppHandle) {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use tauri_plugin_updater::Error;

    /// No byte for this long, and the download counts as failed. Only a
    /// stall ends it, so a slow line still gets there.
    const STALL: Duration = Duration::from_secs(60);

    let Some(update) = app
        .state::<Found>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    else {
        return;
    };
    let Some(ticket) = with(&app, |state| state.start_download()) else {
        return;
    };

    // Milliseconds since `start` when the last bytes came.
    let start = Instant::now();
    let last = AtomicU64::new(0);
    let mut got = 0u64;
    let mut shown = None;
    let download = update.download(
        |chunk, total| {
            got += chunk as u64;
            last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
            // The window hears of each percent, or each megabyte when the
            // size is unknown, not of every chunk.
            let step = total.map_or(got >> 20, |total| got * 100 / total.max(1));
            if shown != Some(step) {
                shown = Some(step);
                resend(
                    &app,
                    |state| state.downloading(ticket, got, total),
                    State::patch_updates,
                );
            }
        },
        || {},
    );

    // Ends the download when nobody waits for it, or nothing has come for
    // too long: true for a stall.
    let watched = async {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if !peek(&app, |state| state.fetching(ticket)) {
                return false;
            }
            let quiet = start
                .elapsed()
                .saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)));
            if quiet > STALL {
                return true;
            }
        }
    };

    let failed = tokio::select! {
        done = download => match done {
            Ok(bytes) => Ok(bytes),
            Err(e) => {
                note(&app, &format!("cannot download the update: {e}"));
                Err(match e {
                    Error::Reqwest(_) => "No connection",
                    // The server answered, but not with the file.
                    Error::Network(_) => "Download not available",
                    Error::Minisign(_) | Error::SignatureUtf8(_) => "The download failed its check",
                    _ => "Could not download",
                })
            }
        },
        stalled = watched => {
            if !stalled {
                return;
            }
            note(&app, "the update download stalled");
            Err("Connection lost")
        }
    };

    let bytes = match failed {
        Ok(bytes) => bytes,
        Err(reason) => return with(&app, |state| state.download_failed(ticket, reason)),
    };

    if !with(&app, |state| state.downloaded(ticket)) {
        return;
    }

    let installed = guarded(spawn_blocking(move || {
        update.install(&bytes).map_err(|e| e.to_string())
    }))
    .await;
    match installed {
        Ok(()) => app.restart(),
        Err(reason) => {
            note(&app, &format!("cannot install the update: {reason}"));
            with(&app, |state| state.install_failed())
        }
    }
}

/// Stop the update's download; it is offered again.
#[tauri::command]
fn cancel_update(app: AppHandle) {
    with(&app, |state| state.cancel_update());
}

/// Look for a newer Rollport as the app opens, or not. Turned on, it looks
/// now.
#[tauri::command]
fn set_update_check(app: AppHandle, check: bool) {
    Remembered::change(&app, |remembered| remembered.no_update_check = !check);
    if with(&app, |state| state.set_update_check(check)) {
        spawn(check_update(app));
    }
}

pub fn run() {
    // NVIDIA's explicit sync on Wayland crashes WebKitGTK with Error 71; off,
    // the GPU still draws. Safe: no other thread has started yet.
    #[cfg(target_os = "linux")]
    if std::path::Path::new("/proc/driver/nvidia").exists()
        && std::env::var_os("__NV_DISABLE_EXPLICIT_SYNC").is_none()
    {
        unsafe { std::env::set_var("__NV_DISABLE_EXPLICIT_SYNC", "1") };
    }

    // WebKitGTK aborts on a view transition when it draws without the GPU
    // (set by hand, see the help) and in the AppImage's older copy, so the
    // page skips them there. An AppImage sets APPIMAGE.
    let no_transitions = cfg!(target_os = "linux")
        && (std::env::var_os("APPIMAGE").is_some()
            || [
                "WEBKIT_DISABLE_DMABUF_RENDERER",
                "WEBKIT_DISABLE_COMPOSITING_MODE",
            ]
            .iter()
            .any(|name| std::env::var(name).is_ok_and(|value| value != "0")));

    tauri::Builder::default()
        .append_invoke_initialization_script(format!(
            "window.__ROLLPORT_NO_TRANSITIONS__ = {no_transitions}; window.__ROLLPORT_VERSION__ = {:?};",
            env!("CARGO_PKG_VERSION")
        ))
        .manage(Found(Mutex::new(None)))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("thumb", |context, request, responder| {
            serve_thumbnail(context.app_handle(), request, responder)
        })
        .on_window_event(|window, event| {
            dropped(window.app_handle(), event);
            closing(window, event)
        })
        .setup(|app| {
            let handle = app.handle().clone();

            // A panic outside a guarded task would leave no trace on Windows.
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new({
                let handle = handle.clone();
                move |panic| {
                    note(&handle, &format!("panic: {panic}"));
                    previous(panic)
                }
            }));

            // A file that does not parse is left for a person to put right,
            // and the app starts as if it had none.
            let remembered = Remembered::read(&handle).unwrap_or_else(|reason| {
                note(&handle, &reason);
                Remembered::default()
            });
            let check_updates = !remembered.no_update_check;

            // First, before anything can ask for it.
            let mut state = State::new(
                handle
                    .path()
                    .picture_dir()
                    .ok()
                    .map(|pictures| pictures.join("iPhone")),
                remembered.destination.clone(),
                remembered.folders,
                check_updates,
            );
            let folder = remembered.destination.map(|path| state.start_folder_reading(path));
            handle.manage(Current(Mutex::new(Held { state, sent: None })));

            #[cfg(target_os = "macos")]
            menu(&handle)?;

            // Hidden until it has its size, so it does not open small and then
            // jump.
            if let Some(window) = handle.get_webview_window("main") {
                zoom_to(&handle, &window, remembered.zoom.unwrap_or(1.0));
                window.show()?;
                // After an update Tauri reopens the app in the background
                // (`open -g` on macOS), which leaves the window behind
                // whatever was in front, so it looks as if nothing reopened.
                window.set_focus()?;
            }

            // Where you left off, opened as the state was made.
            if let Some(folder) = folder {
                spawn(read(handle.clone(), folder));
            }

            if check_updates {
                spawn(check_update(handle.clone()));
            }

            // The listen stream borrows its connection and is not Send, so it
            // cannot live on the shared runtime.
            std::thread::spawn(move || watch(handle));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            flow,
            choose_device,
            choose_destination,
            use_suggested_destination,
            start_import,
            cancel_import,
            set_range,
            set_favorites_only,
            set_takes,
            set_layout,
            rescan,
            reveal_destination,
            show_help,
            install_update,
            cancel_update,
            set_update_check,
            zoom
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::{Library, Remembered, Setting, Takes, phone, write_setting};

    #[test]
    fn a_layout_save_cannot_change_the_layout_during_an_import() {
        let dir = std::env::temp_dir().join(format!("rollport-layout-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let library = Library::create(&dir).unwrap();
        library
            .write_setting(&Setting::Layout("{name}".into()))
            .unwrap();
        let import_lock = phone::lock_folder(&dir).unwrap().unwrap().unwrap();
        let new_layout = Setting::Layout("new_{name}".into());
        assert!(write_setting(&dir, &new_layout).is_err());
        assert_eq!(
            library.setting("layout").unwrap().as_deref(),
            Some("{name}")
        );

        drop(import_lock);
        write_setting(&dir, &new_layout).unwrap();
        write_setting(&dir, &Setting::Takes(Takes::read("photos"))).unwrap();
        assert_eq!(
            library.setting("layout").unwrap().as_deref(),
            Some("new_{name}")
        );

        drop(library);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// No file is nothing remembered; what is saved reads back, also the
    /// name 0.3.0 wrote; a file that does not parse is an error, not a
    /// blank that would be saved over it.
    #[test]
    fn what_the_app_remembers_reads_back() {
        let dir = std::env::temp_dir().join(format!("rollport-remembered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("settings.json");
        assert!(Remembered::read_at(&file).unwrap().destination.is_none());

        Remembered {
            destination: Some("/tmp/x".into()),
            folders: [("key".into(), "/tmp/y".into())].into(),
            zoom: Some(1.25),
            no_update_check: true,
        }
        .save_at(&file);
        assert!(!dir.join("settings.json.new").exists());

        let read = Remembered::read_at(&file).unwrap();
        assert_eq!(read.destination, Some("/tmp/x".into()));
        assert_eq!(read.folders.get("key"), Some(&"/tmp/y".into()));
        assert_eq!(read.zoom, Some(1.25));
        assert!(read.no_update_check);
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("no_update_check")
        );

        std::fs::write(&file, "{ not json").unwrap();
        assert!(Remembered::read_at(&file).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panic_in_a_guarded_task_is_its_failure() {
        let failed =
            tauri::async_runtime::block_on(super::guarded::<(), String>(super::spawn(async {
                panic!("the phone went away")
            })));

        assert_eq!(
            failed,
            Err("stopped unexpectedly: the phone went away".into())
        );
    }
}
