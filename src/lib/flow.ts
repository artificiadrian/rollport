import { invoke } from "@tauri-apps/api/core"
import type { Question } from "../../site/src/help"

// The shape Rust publishes, mirrored for the window to render. Names match
// their Rust counterparts, so neither side means something else by them.

export type Device =
    | { state: "ready"; udid: string; name: string; version: string }
    | { state: "waiting"; udid: string; need: Need }

/// What a person must do before a phone will talk to us.
export type Need =
    | { need: "trust" }
    | { need: "unlock" }
    | { need: "replug" }
    | { need: "failed"; reason: string }

/// Where the photos come from. It changes on its own, so it is one field of
/// the view rather than the shape of it.
export type Source =
    | { source: "unavailable"; reason: string }
    | { source: "missing" }
    /// `chosen` is null while a copy winds down or a report waits for a phone
    /// that is not among them.
    | { source: "listed"; devices: Device[]; chosen: Device | null }

/// What the reader is doing while the window shows the camera folder count.
export type Phase = "counting" | "reading-photos" | "checking-edits"

/// The chosen phone's camera roll: being read, or read.
export type Roll =
    | {
          roll: "reading"
          phase: Phase
          seen: number
          /// The photo just found, by path on the phone.
          latest: string | null
          /// Why the last walk failed: a locked phone, or anything else. It
          /// is tried again until one gets through.
          failed: Need | null
      }
    | {
          roll: "done"
          /// Whether this scan could read which items are favorites.
          favoritesAvailable: boolean
          /// What the folder's takes and the range let through. Its newest
          /// are the prints of a screen with nothing new.
          all: Batch
          /// Those of them the folder has never taken.
          new: Batch
          /// The files are dated by when they were written on the phone:
          /// Photos' record could not be read.
          undated: boolean
          /// Edits and iCloud originals that could not be read. They may
          /// still be on the phone.
          missed: number
          /// New files of each kind in the range, whatever the folder takes.
          /// Edits are counted with their photo.
          counts: Counts
          /// New photos and videos of the kinds the folder takes that are in
          /// the Hidden album, whether it takes them or not.
          hidden: number
      }

/// What could not be copied. One bad file does not end a run.
export type Trouble = { failed: number; name: string; reason: string }

/// What a run did, and how it ended.
export type Report = {
    imported: number
    /// What was actually fetched, and how long it took to fetch it.
    bytes: number
    seconds: number
    trouble: Trouble | null
    /// The newest few it copied.
    newest: Print[]
    /// The phone it copied from: the prints are that phone's.
    udid: string
    /// That phone's name, to ask for it once it has left.
    name: string
    /// What it did, as text to paste into a report of a problem.
    details: string
} & (
    | { end: "done" }
    | { end: "stopped" }
    /// Stopped before the next file would leave the disk too full.
    | { end: "full" }
    /// The phone left during the copy.
    | { end: "unplugged" }
    /// Another import holds the folder: nothing went wrong, it waits.
    | { end: "busy" }
    | { end: "failed"; reason: string }
)

/// The import while it runs, then what it did.
export type Run =
    | {
          run: "copying"
          done: number
          total: number
          bytes: number
          totalBytes: number
          /// Seconds left, or null while the rate is not worth quoting.
          eta: number | null
          /// The file that landed last.
          latest: Print | null
      }
    | ({ run: "finished" } & Report)

/// The destination, and how far we have got with it. A folder's own answers
/// live inside the one variant that has them, so they can never be defaulted.
export type Folder =
    /// `suggested` is ~/Pictures/iPhone, where the system has Pictures.
    | { folder: "unset"; suggested: string | null }
    | { folder: "opening"; path: string }
    | { folder: "broken"; path: string; reason: string }
    | {
          folder: "known"
          path: string
          /// Files here were named with the layout, so it cannot change.
          frozen: boolean
          /// When it last took anything, in seconds. Null until it has.
          lastImport: number | null
          /// Room an import may use on its disk. Huge when the disk will not say.
          free: number
          network: boolean
          layout: string
          /// What the layout names IMG_0001.HEIC, taken on 2 September 2026.
          example: string
          /// What it takes in: each kind, and the Hidden album.
          takes: Takes
      }

/// Files to import, and what they are.
export type Batch = {
    /// Every file the folder gets, each Live Photo's clip and each edit too.
    files: number
    /// Photos and videos as the Photos app counts them: a Live Photo with its
    /// clip is one, an edit is part of its photo. When there is nothing else,
    /// the files.
    items: number
    bytes: number
    /// The items by kind: a Live Photo video is one whose still is not here.
    kinds: Counts
    /// Edits whose original is not here, each an item of its own.
    edits: number
    /// The newest few, by path on the phone, newest first. Never a file that
    /// rides along.
    newest: Print[]
}

/// A file the window shows as a print: its photo, or the icon of what it is.
export type Print = { path: string; name: string; kind: Kind; edit: boolean }

/// How far back this run reaches. `last` keeps counting from today; `between`
/// is two fixed days.
export type Range =
    | { range: "everything" }
    | { range: "last"; days: number }
    | { range: "between"; from: string; to: string }

/// Each kind of file, as Rust names it (Kind::name) and the window says it, in
/// the order Options lists them.
export const KINDS = [
    { kind: "photos", noun: "photos" },
    { kind: "livePhotos", noun: "Live Photos" },
    { kind: "liveVideos", noun: "Live Photo videos" },
    { kind: "videos", noun: "videos" },
    { kind: "screenshots", noun: "screenshots" },
    { kind: "screenRecordings", noun: "screen recordings" },
] as const
export type Kind = (typeof KINDS)[number]["kind"]
/// The kinds a folder takes in, and "hidden" when it takes the photos and
/// videos of the Hidden album too.
export type Takes = (Kind | "hidden")[]
/// What a new folder takes: every kind, and nothing from the Hidden album.
export const EVERYTHING: Takes = KINDS.map(({ kind }) => kind)
export type Counts = Record<Kind, number>

/// The facts Rust holds, side by side. What to show is worked out from them
/// in `screen`.
export type Flow = {
    source: Source
    folder: Folder
    roll: Roll | null
    run: Run | null
    range: Range
    favoritesOnly: boolean
    /// The date ranges Options offers, in its order, each with the new
    /// photos and videos the folder takes in it once the roll is read.
    presets: { range: Range; items: number | null }[]
    updates: Updates
}

/// Whether the app looks for a newer Rollport as it opens, and the one it
/// found. Null during a copy, which an install would end.
export type Updates = { check: boolean; newer: Newer | null }

/// A newer Rollport: offered for a click, downloading (bytes so far, of how
/// many), being installed, to try again after a download that failed, or to
/// fetch by hand, for a copy that does not update itself or could not install
/// it.
export type Newer = { version: string } & (
    | { stage: "offered" | "installing" }
    | { stage: "downloading"; got: number; total: number | null }
    | { stage: "retry"; reason: string }
    | { stage: "manual"; reason: string | null }
)

/// The newer Rollport in the settings menu: its button, the line under its
/// version, whether that line is a failure, and what a click does.
export type Offer = {
    label: string
    sub: string
    failed: boolean
    act: "install" | "cancel" | "website" | null
}

export function offer(newer: Newer): Offer {
    switch (newer.stage) {
        case "offered":
            return {
                label: "Update",
                sub: "Restarts to update",
                failed: false,
                act: "install",
            }
        case "downloading":
            return {
                label: "Cancel",
                sub: newer.total
                    ? `${size(newer.got)} of ${size(newer.total)}`
                    : `${size(newer.got)} so far`,
                failed: false,
                act: "cancel",
            }
        case "installing":
            return {
                label: "Updating",
                sub: "Installing, then restarting",
                failed: false,
                act: null,
            }
        case "retry":
            return {
                label: "Try again",
                sub: newer.reason,
                failed: true,
                act: "install",
            }
        case "manual":
            return {
                label: "Download",
                sub: newer.reason ?? "Download it from the website",
                failed: newer.reason !== null,
                act: "website",
            }
    }
}

/// Nothing plugged in and nothing chosen: what the window shows before Rust
/// has said anything.
export const QUIET: Flow = {
    source: { source: "missing" },
    folder: { folder: "unset", suggested: null },
    roll: null,
    run: null,
    range: { range: "everything" },
    favoritesOnly: false,
    presets: [],
    updates: { check: true, newer: null },
}

/// One thing the window is waiting for, said once: a drawing of what it is
/// about, a title, one instruction, and what the machine said.
export type Said = {
    art: "phone" | "lock" | "trust" | "folder" | "trouble"
    title: string
    detail: string
    /// What the machine said, under what a person can act on.
    reason: string
    /// Something the app keeps doing by itself, said in a small pill.
    status: string | null
    /// Help pages that fit what went wrong, under it.
    links?: Link[]
    /// A Check again button: the app will not try again by itself.
    again?: true
}

/// A help page, the question on Troubleshooting to open it at, and the
/// words of its link.
export type Link = {
    page: Extract<Page, "troubleshooting" | "apple-devices">
    section?: Question | undefined
    label: string
}

/// The Troubleshooting page, for anything that went wrong, opened at the
/// question about it.
const troubleshooting = (section: Question): Link[] => [
    { page: "troubleshooting", section, label: "Troubleshooting" },
]

/// What the window shows. `setup` is drawn by Setup, before there is a
/// folder; every other screen by Sync.
export type Screen =
    | {
          screen: "setup"
          said: Said
          /// The folder step's button, when there is one to press, and a
          /// folder to offer before the dialog, as the window names it.
          offer: null | { suggested: string | null }
      }
    /// The phone will not talk to us yet, or its camera roll will not open.
    | { screen: "prompt"; said: Said }
    | { screen: "counting"; found: number; phase: Phase }
    | {
          screen: "current"
          detail: string
          badge: "done"
          /// Check again waits: an update is installing.
          blocked: boolean
      }
    | {
          screen: "ready"
          /// Numbers, not words: the window says them in its own format.
          items: number
          bytes: number
          details: string
          /// Import waits: an update is installing, and the restart would
          /// end the copy.
          blocked: boolean
          /// Worth saying before Import, but not worth refusing over, under
          /// the button. `space`: the run will stop when the disk is too
          /// full; a note is advice. `again` adds Check again: the app will
          /// not try again by itself.
          warning: {
              tone: "space" | "note"
              text: string
              again?: true
          } | null
      }
    | {
          screen: "importing"
          percent: number
          caption: string
          progress: string
          left: string
      }
    | {
          screen: "done"
          title: string
          detail: string
          /// What the machine said, when the run failed or a file would not
          /// copy.
          reason: string
          badge: Badge
          /// The one button: go on with what is left, or look again once
          /// nothing is left. "later" is Continue, shown but not yet usable:
          /// the phone must be connected, trusted or unlocked first, or an
          /// update is installing. "counting" is that Continue while what is
          /// left is counted, and "reading" no button while the camera roll
          /// is read: Continue turns a spinner, or the line under it does.
          next: "continue" | "later" | "counting" | "rescan" | "reading" | null
          /// What Continue is called: Import after a run that copied
          /// nothing, which it starts again, and Checking while what is left
          /// is counted, so it is not taken for a run that goes on alone.
          button: "Import" | "Continue" | "Checking…"
          /// What to do now, under the buttons.
          after: string
          /// Another iPhone, ready while the report waits for its own: the
          /// line under the buttons offers it after `after`.
          other: { udid: string; name: string } | null
          /// Help with what went wrong.
          links: Link[]
      }

/// The mark on the front print of a report: how the run ended.
export type Badge = "done" | "stopped" | "full" | "unplugged" | "trouble"

/// The words with their first letter in capitals.
export function capital(words: string) {
    return words.charAt(0).toUpperCase() + words.slice(1)
}

/// What a folder takes in, as the window says it, short enough for one line:
/// "All media", "No screenshots", "Videos only", or "3 of 6 kinds". A Live
/// Photo's videos only count while the Live Photos do.
export function named(takes: Takes) {
    const kinds = KINDS.filter(
        ({ kind }) => kind !== "liveVideos" || takes.includes("livePhotos"),
    )
    const on = kinds.filter(({ kind }) => takes.includes(kind))
    const off = kinds.filter(({ kind }) => !takes.includes(kind))
    const [first] = on
    const words =
        off.length === 0
            ? "all media"
            : off.length === 1
              ? `no ${off[0]?.noun}`
              : on.length === 1 && first
                ? `${first.noun} only`
                : `${on.length} of ${kinds.length} kinds`
    return capital(words)
}

/// Put Favorites first so it stays visible even when a long date range is cut off.
export function summary(range: Range, takes: Takes, favoritesOnly: boolean) {
    const what = named(takes)
    const dates = when(range)
    const selection = favoritesOnly
        ? `Only favorites, ${range.range === "between" ? dates : dates.toLowerCase()}`
        : dates
    return `${selection}, ${what.charAt(0).toLowerCase()}${what.slice(1)}`
}

/// A range as one string, because that is what a menu can carry.
export function keyOf(range: Range) {
    return range.range === "last" ? `last:${range.days}` : range.range
}

/// A range as the window says it. Two dates read as the days they are.
export function when(range: Range) {
    switch (range.range) {
        case "everything":
            return "Any date"
        case "last":
            return range.days === 365
                ? "Last 12 months"
                : `Last ${range.days} days`
        case "between":
            return span(range.from, range.to)
    }
}

/// What a file can be called. A folder keeps whichever it was created with.
export const LAYOUTS = [
    {
        layout: "{taken:%Y-%m-%d_%H-%M-%S}_{name}",
        name: "Date and time in the name",
        example: "2026-09-02_15-04-11_IMG_0001.HEIC",
    },
    {
        layout: "{taken:%Y}/{taken:%m}/{name}",
        name: "Year and month folders",
        example: "2026/09/IMG_0001.HEIC",
    },
    {
        layout: "{name}",
        name: "The phone’s own name",
        example: "IMG_0001.HEIC",
    },
]

/// The count can stand still while Photos finishes or edits are checked.
export const SCAN: Record<Phase, string> = {
    counting: "Scanning the camera roll…",
    "reading-photos": "Reading photo details…",
    "checking-edits": "Checking edits and originals…",
}

/// A scan can only see originals available on the phone.
export const ICLOUD = "Originals stored only in iCloud are excluded."

/// Up to date compares the selection with the folder's history. A file
/// stays in that history even after someone moves or deletes it.
function history(n: number, favoritesOnly: boolean) {
    if (favoritesOnly && n === 0)
        return "No favorites on this iPhone match these dates and media types."
    return n === 0
        ? "Rollport found no matches on this iPhone for these dates and media types."
        : n === 1
          ? "The only match is in this folder’s import history."
          : `All ${count(n)} matches are in this folder’s import history.`
}

/// A span that has already happened, as a person would say it.
export function elapsed(seconds: number) {
    const unit = (n: number, one: string) => `${n} ${n === 1 ? one : `${one}s`}`

    if (seconds < 60) return unit(Math.max(seconds, 1), "second")

    const minutes = Math.round(seconds / 60)

    if (minutes < 60) return unit(minutes, "minute")

    const hours = Math.floor(minutes / 60)
    const rest = minutes % 60

    return rest === 0
        ? unit(hours, "hour")
        : `${unit(hours, "hour")} ${unit(rest, "minute")}`
}

/// How long is left, said the way a person would say it. Under a minute it is
/// not worth a number; past that it is the same phrase as a span that has
/// already happened, which is why that one does the spelling.
export function duration(seconds: number) {
    return seconds < 45
        ? "Less than a minute left"
        : `About ${elapsed(Math.max(seconds, 60))} left`
}

/// A day as a person would name it, for saying how long it has been.
export function since(seconds: number) {
    const when = new Date(seconds * 1000)
    const midnight = (d: Date) =>
        new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()

    const today = new Date()
    const days = Math.round((midnight(today) - midnight(when)) / 86400000)

    if (days <= 0) return "today"
    if (days === 1) return "yesterday"

    return when.toLocaleDateString(undefined, {
        day: "numeric",
        month: "long",
        // The year only when it is not this one; "4 March 2025" says something
        // "4 March" does not, and every other day it is noise.
        ...(when.getFullYear() === today.getFullYear()
            ? {}
            : { year: "numeric" }),
    })
}

/// Two days as one phrase. Intl knows how a range is said here — "4–11 Sep"
/// in one place, "Sep 4 – 11" in another.
export function span(from: string, to: string) {
    const start = new Date(`${from}T00:00:00`)
    const end = new Date(`${to}T00:00:00`)
    const thisYear = new Date().getFullYear()

    // The year only when it is not this one; it says nothing every other day.
    const shape: Intl.DateTimeFormatOptions = {
        day: "numeric",
        month: "short",
        ...(start.getFullYear() === thisYear && end.getFullYear() === thisYear
            ? {}
            : { year: "numeric" }),
    }

    return new Intl.DateTimeFormat(undefined, shape).formatRange(start, end)
}

export function count(n: number) {
    return n.toLocaleString()
}

export function size(bytes: number) {
    const units = ["B", "KB", "MB", "GB", "TB"]
    // One decimal below 10 of a unit, as it rounds: 9.96 MB is "10 MB".
    const shown = (n: number, unit: number) =>
        n.toFixed(n < 9.95 && unit > 0 ? 1 : 0)
    let n = bytes
    let unit = 0

    // The next unit once the number would show as 1000: "1.0 MB", not
    // "1000 KB".
    while (Number(shown(n, unit)) >= 1000 && unit < units.length - 1) {
        n /= 1000
        unit++
    }

    // A no-break space: "1.7" and "GB" never land on two lines.
    return `${shown(n, unit)}\u00A0${units[unit]}`
}

/// A page of the help on the website, as Rust's `Page` names it.
export type Page = "help" | "download" | "troubleshooting" | "apple-devices"

/// Each command Rust answers, with what it takes: the window's whole access
/// to the system. `null` takes nothing.
export type Commands = {
    flow: null
    start_import: null
    cancel_import: null
    choose_device: { udid: string }
    choose_destination: null
    use_suggested_destination: null
    reveal_destination: null
    show_help: { page: Page; section?: Question | undefined }
    set_range: { range: Range }
    set_favorites_only: { enabled: boolean }
    set_takes: { takes: Takes }
    set_layout: { layout: string }
    rescan: null
    zoom: { step: "in" | "out" | "actual" }
    install_update: null
    cancel_update: null
    set_update_check: { check: boolean }
}

/// The arguments a command takes, none when it takes nothing.
type Args<C extends keyof Commands> = Commands[C] extends null
    ? []
    : [Commands[C]]

/// Ask Rust for something, and only show what it changes when the next flow
/// comes. The answer comes back as a promise.
export function ask<C extends keyof Commands, T = void>(
    command: C,
    ...args: Args<C>
): Promise<T> {
    return invoke<T>(command, args[0] ?? undefined)
}

/// Ask Rust for something and forget it: a refusal is logged.
export function tell<C extends keyof Commands>(command: C, ...args: Args<C>) {
    ask(command, ...args).catch((e) => console.error(command, e))
}

/// A folder as the window names it, from whole to shortest, for a place too
/// narrow for all of it. Rust sends the home folder as ~; a drive is its
/// name. Both are kept first, so the shorter forms leave out the middle; the
/// folder's own name always stays.
export function places(path: string): string[] {
    const sep = path.includes("\\") ? "\\" : "/"
    const short = path.replace(
        /^\/(Volumes|mnt|media\/[^/]+|run\/media\/[^/]+)\/(?=[^/])/,
        "",
    )
    const parts = short.split(sep)
    const root = parts[0]
    const name = parts.at(-1) ?? short
    const all = [short]
    // The root, then the last `kept` folders: the middle gives way first.
    for (let kept = parts.length - 2; kept >= 1; kept--)
        all.push([root, "…", ...parts.slice(-kept)].join(sep))
    if (parts.length > 1) all.push(`…${sep}${name}`)
    return all
}

/// ⌘ and Finder on a Mac; Ctrl and Explorer on Windows; Ctrl and the
/// system's file manager on Linux, which has no one name for it.
export const mac = navigator.userAgent.includes("Mac")
export const linux = !mac && navigator.userAgent.includes("Linux")

type Waiting = "unavailable" | "missing" | Need["need"]

// One instruction for each thing the phone waits for. Every one of them
// clears by itself once it is done, so none of them has a button.
const WAITING: Record<Waiting, Omit<Said, "reason">> = {
    unavailable: {
        art: "trouble",
        title: "Cannot see iPhones",
        detail: mac
            ? "Unplug the cable and plug it in again. If that does not help, restart the Mac."
            : linux
              ? "The usbmuxd service does not answer. Restart usbmuxd, or install it if it is missing."
              : "Open Apple Devices, then plug the iPhone in again. If you do not have it, get it from the Microsoft Store.",
        status: "Checking again every few seconds",
        // Commands are typed from the help, where they can be copied.
        links: linux
            ? [
                  {
                      page: "troubleshooting",
                      section: "linux-usbmuxd",
                      label: "How to fix usbmuxd",
                  },
              ]
            : mac
              ? troubleshooting("nothing-happens")
              : [
                    { page: "apple-devices", label: "Get Apple Devices" },
                    ...troubleshooting("windows-apple-devices"),
                ],
    },
    missing: {
        art: "phone",
        title: "Connect your iPhone",
        // What comes next as well: a locked iPhone that has not trusted this
        // computer does not show up at all, so this is the only screen to say it.
        detail: "Plug it in with a USB cable and unlock it. If it asks whether to trust this computer, tap Trust.",
        status: "Looking for an iPhone",
    },
    trust: {
        art: "trust",
        title: "Tap Trust on the iPhone",
        detail: "The iPhone asks whether to trust this computer. Tap Trust, then enter your passcode.",
        status: "Waiting for the iPhone",
    },
    unlock: {
        art: "lock",
        title: "Unlock the iPhone",
        detail: "Unlock it with your passcode. If it asks whether to trust this computer, tap Trust.",
        status: "Waiting for the iPhone",
    },
    replug: {
        art: "phone",
        title: "Trust was refused",
        detail: "Unplug the iPhone and plug it in again. Then tap Trust when it asks.",
        status: null,
    },
    failed: {
        art: "trouble",
        links: troubleshooting("cannot-connect"),
        title: "Cannot connect to the iPhone",
        detail: mac
            ? "Unplug the iPhone, unlock it, and plug it in again. Rollport keeps trying to connect."
            : "Unplug the iPhone, unlock it, and plug it in again. If that does not help, restart the computer.",
        status: "Checking again every few seconds",
    },
}

/// What the phone needs before it will talk to us, in words, or null once it
/// talks to us.
export function needs(source: Source): Said | null {
    switch (source.source) {
        case "unavailable":
            // On Windows the reason names usbmuxd, which nobody there knows.
            return {
                ...WAITING.unavailable,
                reason: mac || linux ? source.reason : "",
            }
        case "missing":
            return { ...WAITING.missing, reason: "" }
        case "listed": {
            if (!source.chosen) return { ...WAITING.missing, reason: "" }
            if (source.chosen.state === "ready") return null

            const need = source.chosen.need
            return {
                ...WAITING[need.need],
                reason: need.need === "failed" ? need.reason : "",
            }
        }
    }
}

/// The photos a screen shows on its prints, front first, each keyed by its
/// phone and its path there (two phones each have an IMG_0001), with what it
/// is. On ready, the newest of what is new; on a report, the newest its run
/// copied; otherwise the newest the folder has. And the photo that arrived
/// last while a copy runs or the roll is counted, which the window deals onto
/// them.
export function prints(flow: Flow, shown: Screen) {
    const { roll, run, source } = flow
    const udid = source.source === "listed" ? source.chosen?.udid : undefined
    const on = (phone: string | undefined) => (print: Print) => ({
        key: `${phone ?? ""}${print.path}`,
        name: print.name,
        kind: print.edit ? ("edits" as const) : print.kind,
    })

    const still =
        shown.screen === "ready" && roll?.roll === "done"
            ? roll.new.newest.map(on(udid))
            : run?.run === "finished" && run.newest.length
              ? run.newest.map(on(run.udid))
              : roll?.roll === "done"
                ? roll.all.newest.map(on(udid))
                : []
    // The walk announces only photos, so a path found while counting is one.
    const latest: Print | null =
        run?.run === "copying"
            ? run.latest
            : shown.screen === "counting" &&
                roll?.roll === "reading" &&
                roll.latest
              ? {
                    path: roll.latest,
                    name: roll.latest.split("/").pop() ?? "",
                    kind: "photos",
                    edit: false,
                }
              : null

    return { still, latest: latest && udid ? on(udid)(latest) : null }
}

/// What the window shows, worked out from the facts. The first match wins.
export function screen(flow: Flow): Screen {
    const { folder, roll, run } = flow
    const need = needs(flow.source)

    // A copy only starts into a known folder. One that cannot be read after
    // the run is the thing to fix: the report's buttons need the folder.
    if (folder.folder !== "known") {
        if (need)
            return {
                screen: "setup",
                said: need,
                offer: null,
            }

        return folderStep(folder)
    }

    if (run?.run === "copying") {
        return {
            screen: "importing",
            percent: Math.floor(
                (run.bytes / Math.max(run.totalBytes, 1)) * 100,
            ),
            caption: run.eta === null ? "Importing…" : duration(run.eta),
            progress: `${count(run.done)} of ${count(run.total)}`,
            left: `${size(Math.max(run.totalBytes - run.bytes, 0))} left`,
        }
    }

    const favoritesUnknown =
        flow.favoritesOnly && roll?.roll === "done" && !roll.favoritesAvailable
    const hiddenUnknown =
        roll?.roll === "done" &&
        roll.undated &&
        !folder.takes.includes("hidden") &&
        roll.new.files > 0

    const cannotSelect = favoritesUnknown
        ? "Cannot read Favorites"
        : hiddenUnknown
          ? "Cannot tell which photos are hidden"
          : null

    // A reading that could not see everything cannot say everything is here:
    // people delete from the iPhone once it says so. Without Photos, edits and
    // iCloud originals are not looked for, and a screenshot is a photo.
    const unseen =
        roll?.roll !== "done"
            ? null
            : roll.undated
              ? "Rollport could not read Photos on the iPhone."
              : roll.missed > 0
                ? `${count(roll.missed)} ${roll.missed === 1 ? "edit or iCloud original" : "edits or iCloud originals"} could not be read.`
                : null
    const nothingNew = roll?.roll === "done" && roll.new.files === 0

    // What the last run did outranks what the cable is doing now: pulling the
    // cable is the first thing anybody does once a copy finishes.
    if (run?.run === "finished")
        return report(
            run,
            flow.source,
            roll,
            folder.free,
            installing(flow),
            cannotSelect,
            unseen,
        )

    if (need) return { screen: "prompt", said: need }

    // A locked phone answers lockdown but not its files. Rust keeps asking,
    // so unlocking it is the whole of what to do: the calm lock screen, not a
    // failure. Any other reason the roll will not open is one.
    if (roll?.roll === "reading" && roll.failed !== null) {
        if (roll.failed.need === "unlock")
            return {
                screen: "prompt",
                said: {
                    art: "lock",
                    title: "Unlock the iPhone",
                    detail: "Rollport reads the camera roll as soon as it is unlocked.",
                    reason: "",
                    status: "Waiting for the iPhone",
                },
            }
        return {
            screen: "prompt",
            said: {
                art: "trouble",
                links: troubleshooting("camera-roll"),
                title: "Cannot read the camera roll",
                detail: "Unplug the iPhone and plug it in again. Rollport keeps trying to read the camera roll.",
                reason: roll.failed.need === "failed" ? roll.failed.reason : "",
                status: "Checking again every few seconds",
            },
        }
    }

    if (roll?.roll !== "done")
        return {
            screen: "counting",
            found: roll?.seen ?? 0,
            phase: roll?.phase ?? "counting",
        }

    // Rust refuses to widen a selection when Photos can't identify it.
    if (cannotSelect)
        return {
            screen: "prompt",
            said: {
                art: "trouble",
                title: cannotSelect,
                ...(favoritesUnknown
                    ? {
                          detail: "Rollport couldn’t tell which items are favorites. Check again or turn off Only favorites in Options.",
                      }
                    : {
                          links: troubleshooting("photos-unread"),
                          detail: "Rollport could not read Photos on the iPhone. Check again, or choose Hidden album in Options to include hidden photos.",
                      }),
                reason: "",
                status: null,
                // Rust refuses to look again while an update installs.
                ...(!installing(flow) && { again: true as const }),
            },
        }

    if (nothingNew && unseen)
        return {
            screen: "prompt",
            said: {
                art: "trouble",
                ...(roll.undated && {
                    links: troubleshooting("photos-unread"),
                }),
                title: "Cannot tell if everything is here",
                detail: `${unseen} Check again before you delete anything from the iPhone.`,
                reason: "",
                status: null,
                // Rust refuses to look again while an update installs.
                ...(!installing(flow) && { again: true as const }),
            },
        }

    if (roll.new.files === 0) {
        const last = folder.lastImport

        return {
            screen: "current",
            badge: "done",
            blocked: installing(flow),
            detail: `${history(roll.all.items, flow.favoritesOnly)}${last === null ? "" : `\nThe last import was ${since(last)}.`}`,
        }
    }

    // "312 / 4.1 GB to import": what the button will do, in its own word,
    // and what it weighs. A full disk is said first: it will stop the run.
    const blocked = installing(flow)
    return {
        screen: "ready",
        blocked,
        items: roll.new.items,
        bytes: roll.new.bytes,
        details: breakdown(roll.new),
        warning: blocked
            ? {
                  tone: "note",
                  text: "Rollport is updating and restarts in a moment.",
              }
            : roll.new.bytes > folder.free
              ? {
                    tone: "space",
                    // Photos unread is said too: it changes what comes along. One
                    // line shorter then, to leave room for Check again.
                    text: roll.undated
                        ? `Free up ${size(roll.new.bytes - folder.free)}. Rollport could not read Photos, so dates may be off.`
                        : `Free up ${size(roll.new.bytes - folder.free)}, or choose fewer dates or media types in Options.`,
                    ...(roll.undated && { again: true as const }),
                }
              : roll.undated
                ? {
                      tone: "note",
                      text: "Rollport could not read Photos, so dates may be off and Recently Deleted is imported.",
                      again: true,
                  }
                : unseen
                  ? { tone: "note", text: unseen, again: true }
                  : folder.network
                    ? {
                          tone: "note",
                          text: "If the connection to the network drive drops, the import stops. You can continue it later.",
                      }
                    : null,
    }
}

/// No folder to import into yet, or one that will not open.
function folderStep(
    folder: Exclude<Folder, { folder: "known" }>,
): Extract<Screen, { screen: "setup" }> {
    const broken = folder.folder === "broken"
    const opening = folder.folder === "opening"

    return {
        screen: "setup",
        said: {
            art: broken ? "trouble" : "folder",
            links: broken ? troubleshooting("folder-unusable") : [],
            title: broken
                ? "Cannot use this folder"
                : opening
                  ? `Opening ${places(folder.path)[0]}`
                  : "Choose where photos go",
            detail: broken
                ? `Choose another folder, or check that ${places(folder.path)[0]} is there and you can write to it.`
                : "Each import adds the new photos and videos here.",
            status: folder.folder === "opening" ? "Opening the folder" : null,
            reason: broken ? folder.reason : "",
        },
        // A folder that would not open gets the dialog, not the same offer.
        offer:
            folder.folder === "opening"
                ? null
                : {
                      suggested:
                          folder.folder === "unset" ? folder.suggested : null,
                  },
    }
}

/// What a report's phone needs before Continue, while it is connected.
const GO_ON: Record<Need["need"], string> = {
    trust: "Tap Trust on the iPhone to continue.",
    unlock: "Unlock the iPhone to continue.",
    replug: "Unplug the iPhone and plug it in again to continue.",
    failed: "Rollport cannot connect to the iPhone yet and keeps trying.",
}

/// An update is installing: the restart that ends it would end a copy too.
function installing(flow: Flow) {
    return flow.updates.newer?.stage === "installing"
}

/// What the last run did: a short title, then what happened and what it
/// cost, then what is left or what went wrong; and the one thing to do next.
/// A clean copy can still follow an incomplete scan.
function report(
    run: Report,
    source: Source,
    roll: Roll | null,
    free: number,
    blocked: boolean,
    cannotSelect: string | null,
    unseen: string | null,
): Extract<Screen, { screen: "done" }> {
    const { imported, trouble, bytes, seconds } = run
    const left = roll?.roll === "done" && !cannotSelect ? roll.new.items : null
    const chosen = source.source === "listed" ? source.chosen : null
    // A run that did not do all of it goes on once its phone can be read.
    const unfinished = run.end !== "done" || trouble !== null
    const cost = imported > 0 ? `${size(bytes)} in ${elapsed(seconds)}. ` : ""

    // The report's phone is not here, and another is: the window offers it.
    const ready =
        unfinished && !chosen && source.source === "listed"
            ? source.devices.find(
                  (device) =>
                      device.state === "ready" && device.udid !== run.udid,
              )
            : undefined
    const other = ready?.state === "ready" ? ready : null
    const doubt = cannotSelect
        ? `${cannotSelect}.`
        : left === 0 && unseen
          ? "Check again before you delete anything from the iPhone."
          : null
    const after =
        doubt && chosen?.state === "ready"
            ? ({ next: "rescan", after: doubt } as const)
            : following(
                  chosen,
                  roll,
                  unfinished,
                  imported > 0,
                  run.name || "the iPhone",
                  other !== null,
              )
    // Rust refuses both while an update installs.
    const next = {
        ...after,
        next: !blocked
            ? after.next
            : after.next === "continue"
              ? "later"
              : after.next === "rescan"
                ? null
                : after.next,
        button:
            after.next === "counting"
                ? "Checking…"
                : imported > 0
                  ? "Continue"
                  : "Import",
        other: other && { udid: other.udid, name: other.name },
    } as const

    if (run.end === "busy") {
        return {
            title: "Another import is running",
            detail: "Another import is writing into this folder. Import again once that import is done.",
            reason: "",
            badge: "stopped",
            links: troubleshooting("folder-busy"),
            screen: "done",
            ...next,
        }
    }

    if (run.end === "failed") {
        return {
            title: "Import failed",
            detail:
                imported > 0
                    ? `Rollport imported ${count(imported)} before the failure.`
                    : "Nothing was copied.",
            reason: run.reason,
            badge: "trouble",
            links: troubleshooting("not-copied"),
            screen: "done",
            ...next,
        }
    }

    // What fits is in; the rest needs room first.
    if (run.end === "full") {
        const short = roll?.roll === "done" ? roll.new.bytes - free : 0

        return {
            title:
                imported > 0
                    ? `Imported ${count(imported)}`
                    : "Not enough space",
            detail: `${cost}Free up ${short > 0 ? size(short) : "space"} to import${imported > 0 ? " the rest" : ""}.`,
            reason: "",
            badge: "full",
            links: troubleshooting("not-enough-space"),
            screen: "done",
            ...next,
        }
    }

    // A run somebody stopped, or whose phone left, says how much of it is
    // left, because that is what Continue will do.
    const rest =
        left === null
            ? ""
            : left
              ? `${count(left)} left to import.`
              : (unseen ?? "No new items found for this selection.")

    if (run.end === "unplugged") {
        return {
            title:
                imported > 0
                    ? `Disconnected after ${count(imported)}`
                    : "iPhone disconnected",
            detail: (cost + rest).trim(),
            reason: "",
            badge: "unplugged",
            links: [],
            screen: "done",
            ...next,
        }
    }

    if (run.end === "stopped") {
        return {
            title:
                imported > 0 ? `Stopped after ${count(imported)}` : "Stopped",
            detail: (cost + rest).trim(),
            reason: "",
            badge: trouble ? "trouble" : "stopped",
            links: trouble ? troubleshooting("not-copied") : [],
            screen: "done",
            ...next,
        }
    }

    // A run that lost files says which one and what it said: the difference
    // between one bad photo and a phone that locked halfway.
    if (trouble) {
        const { failed, name, reason } = trouble
        const which =
            failed === 1
                ? `${name ? capital(name) : "A photo or video"} could not be copied and is still on the iPhone.`
                : `${count(failed)} photos or videos could not be copied and are still on the iPhone.${name ? ` The first was ${name}.` : ""}`

        return {
            title:
                imported > 0
                    ? `Imported ${count(imported)}`
                    : "Nothing could be imported",
            detail: `${cost}${which}`,
            reason,
            badge: "trouble",
            links: troubleshooting("not-copied"),
            screen: "done",
            ...next,
        }
    }

    // A run can find matching copies on disk that were missing from the
    // history. Only files actually fetched contribute to the imported count.
    const result =
        imported > 0
            ? `${cost.trimEnd()}\nNothing was deleted from the iPhone.`
            : "Rollport found matching copies in this folder and copied nothing."
    return {
        title: imported > 0 ? `Imported ${count(imported)}` : "Nothing copied",
        detail: unseen ? `${result} ${unseen}` : result,
        reason: "",
        badge: unseen ? "trouble" : "done",
        links: [],
        screen: "done",
        ...next,
    }
}

/// The report's button, and the line under it. `phone` names the report's
/// phone; with `another` ready in its place, the line leads to the offer of
/// it.
function following(
    chosen: Device | null,
    roll: Roll | null,
    unfinished: boolean,
    copied: boolean,
    phone: string,
    another: boolean,
): Pick<Extract<Screen, { screen: "done" }>, "next" | "after"> {
    // After a run that copied nothing, the Import button says it all.
    const goOn = copied ? "Press Continue to import what is left." : ""

    if (chosen?.state === "ready") {
        // A run that did not do all of it most likely leaves some.
        if (roll?.roll !== "done") {
            if (roll?.failed?.need === "unlock")
                return {
                    next: unfinished ? "later" : null,
                    after: unfinished
                        ? "Unlock the iPhone to continue."
                        : "Unlock the iPhone to look for new photos.",
                }
            if (roll?.failed)
                return {
                    next: unfinished ? "later" : null,
                    after: "Rollport cannot read the camera roll yet and keeps trying.",
                }
            return {
                next: unfinished ? "counting" : "reading",
                after: SCAN[roll?.phase ?? "counting"],
            }
        }
        if (roll.new.items > 0) return { next: "continue", after: goOn }
        return { next: "rescan", after: "You can unplug the iPhone." }
    }

    if (unfinished)
        return {
            next: "later",
            after:
                chosen?.state === "waiting"
                    ? GO_ON[chosen.need.need]
                    : another
                      ? `Connect ${phone} to continue, or`
                      : `Connect ${phone} again to continue.`,
        }

    return {
        next: null,
        after: chosen
            ? "You can unplug the iPhone."
            : "Connect the iPhone to look for new photos.",
    }
}

/// What is new, by kind, and how many files that is: "219 photos and 15
/// videos (324 files)", or "6 photos and 122 edits". The big number counts as
/// the Photos app does, and also each edit or Live Photo video whose photo the
/// folder already has; the files are what the folder gets and what Finder
/// counts. One line, so the warning under the button keeps its room.
function breakdown(batch: Batch) {
    const { kinds } = batch
    const photos = kinds.photos + kinds.livePhotos + kinds.screenshots
    const videos = kinds.videos + kinds.screenRecordings
    const said = (n: number, one: string, many: string) =>
        n > 0 ? `${count(n)} ${n === 1 ? one : many}` : ""

    const parts = [
        said(photos, "photo", "photos"),
        said(videos, "video", "videos"),
        said(kinds.liveVideos, "Live Photo video", "Live Photo videos"),
        said(batch.edits, "edit", "edits"),
    ].filter(Boolean)
    const last = parts.pop()
    const shown = parts.length
        ? `${parts.join(", ")} and ${last}`
        : (last ?? "")
    const files = said(batch.files, "file", "files")

    return batch.files > batch.items && shown
        ? `${shown} (${files})`
        : shown || files
}
