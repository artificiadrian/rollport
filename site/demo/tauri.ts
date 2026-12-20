// The Rust side of Rollport, faked for the site: an iPhone with 312 new photos
// and videos, and an import that takes six seconds. scripts/demo.ts strips the
// types and runs this in the demo page before the app starts.
//
// The flows are typed with the app's own Flow, so a change there that this
// file does not follow fails the site's type check.
import type {
    Batch,
    Commands,
    Counts,
    Flow,
    Print,
    Range,
    Run,
    Takes,
} from "../../src/lib/flow"

/** What a new folder takes, as EVERYTHING in flow.ts: this file runs without imports. */
const EVERYTHING: Takes = [
    "photos",
    "livePhotos",
    "liveVideos",
    "videos",
    "screenshots",
    "screenRecordings",
]

/** The demo's camera roll holds photos and videos only. */
function kinds(photos: number, videos: number): Counts {
    return {
        photos,
        livePhotos: 0,
        liveVideos: 0,
        videos,
        screenshots: 0,
        screenRecordings: 0,
    }
}

/** What the demo tells the page around it. */
/** The photo in front, which the app tints its window with: a file in demo/photos/. */
export type DemoMessage = { rollport: "photo"; name: string }

type Listener = (event: { event: string; id: number; payload: Flow }) => void

demo()

function demo() {
    // The site's dev switch can show another system's app (?os=windows): the
    // app reads the system from the user agent once, as it loads, after this.
    const os = new URLSearchParams(location.search).get("os")
    const agents: Record<string, string> = {
        mac: "Macintosh",
        windows: "Windows NT 10.0",
        linux: "X11; Linux x86_64",
    }
    const agent = os ? agents[os] : undefined
    if (agent) Object.defineProperty(navigator, "userAgent", { value: agent })

    const GB = 1_000_000_000
    const BYTES = 4.1 * GB
    const RATE = 20_000_000
    /** How long the demo's import runs, and how long the camera roll takes to read. */
    const IMPORT_MS = 6000
    const COUNT_MS = 2400

    const photo = (name: string) => `/DCIM/100APPLE/${name}.svg`
    const print = (name: string): Print => ({
        path: photo(name),
        name: `${name}.svg`,
        kind: "photos",
        edit: false,
    })
    const landed = ["forest", "dunes", "flowers", "aurora", "beach", "forest"]

    /** A still for the site's pictures (scripts/demo.ts): one screen, held. */
    const still = new URLSearchParams(location.search).get("state")

    const chosen = {
        state: "ready",
        udid: "00008130-001A",
        name: "iPhone",
        version: "26.0",
    } as const

    // The 312 new ones: 298 photos and 14 videos, no Live Photo clips, taken
    // over the days since the folder's last import, evenly, newest first.
    const PHOTOS = 298
    const VIDEOS = 14
    const TOTAL = PHOTOS + VIDEOS
    const DAY = 86_400_000
    const SPAN = 210

    // Before them, already in the folder: 4,210 more over the six years before.
    const OLDER_PHOTOS = 4034
    const OLDER_VIDEOS = 176
    const OLDER_BYTES = 11.7 * GB
    const OLDER_TOTAL = OLDER_PHOTOS + OLDER_VIDEOS
    const OLDER_SPAN = 6 * 365

    /** Every eighth photo or video is a favorite. Track copies by file so
     * changing filters still offers only the files left to import. */
    function sample(kind: "photos" | "videos", count: number, older: boolean) {
        const span = older ? OLDER_SPAN : SPAN
        return Array.from({ length: count }, (_, i) => ({
            kind,
            age: (older ? SPAN : 0) + Math.floor(((i + 0.5) * span) / count),
            favorite: i % 8 === 0,
            copied: older,
        }))
    }
    const files = [
        ...sample("photos", PHOTOS, false),
        ...sample("videos", VIDEOS, false),
        ...sample("photos", OLDER_PHOTOS, true),
        ...sample("videos", OLDER_VIDEOS, true),
    ].sort((a, b) => a.age - b.age)

    /** Match the phone's local calendar day against the two dates in Options. */
    function matching(range: Range, takes: Takes) {
        const now = new Date()
        const today = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate())
        const newest =
            range.range === "between" ? (today - Date.parse(range.to)) / DAY : 0
        const oldest =
            range.range === "between"
                ? (today - Date.parse(range.from)) / DAY
                : range.range === "last"
                  ? range.days - 1
                  : Infinity
        return files.filter(
            (file) =>
                (!flow.favoritesOnly || file.favorite) &&
                takes.includes(file.kind) &&
                file.age >= newest &&
                file.age <= oldest,
        )
    }

    /** The files that would land, newest first. */
    function fresh(range: Range, takes: Takes) {
        return matching(range, takes).filter((file) => !file.copied)
    }

    /** The counts and prints shown for a selection, including older imports on Up to date. */
    function tally(selected: typeof files): Batch {
        const photos = selected.filter((file) => file.kind === "photos").length
        const newer = selected.filter((file) => file.age < SPAN).length
        const older = selected.length - newer
        // The home page starts its glow with the front print (firstPhoto in src/pages/index.astro).
        const names =
            selected[0] && selected[0].age < 30
                ? ["sunset", "lake", "city"]
                : ["forest", "beach", "dunes"]
        return {
            files: selected.length,
            items: selected.length,
            bytes:
                (BYTES * newer) / TOTAL + (OLDER_BYTES * older) / OLDER_TOTAL,
            kinds: kinds(photos, selected.length - photos),
            edits: 0,
            newest: names.slice(0, selected.length).map(print),
        }
    }

    /** The date ranges Options offers, with what each brings (PRESETS in state.rs). */
    function presets(takes: Takes): Flow["presets"] {
        const ranges: Range[] = [
            { range: "everything" },
            { range: "last", days: 7 },
            { range: "last", days: 30 },
            { range: "last", days: 365 },
        ]
        return ranges.map((range) => ({
            range,
            items: fresh(range, takes).length,
        }))
    }

    /** The kinds the visitor chose, or all of them before there is a folder. */
    function takes(): Takes {
        return flow.folder.folder === "known" ? flow.folder.takes : EVERYTHING
    }

    /** The files in this import, after all filters and previous copies. */
    function current() {
        return fresh(flow.range, takes())
    }

    /** Count the dates for the chosen kinds, and the kinds for the chosen dates. */
    function read(): Pick<Flow, "roll" | "presets"> {
        return {
            roll: {
                roll: "done",
                all: tally(matching(flow.range, takes())),
                new: tally(current()),
                favoritesAvailable: true,
                undated: false,
                missed: 0,
                hidden: 0,
                counts: tally(fresh(flow.range, EVERYTHING)).kinds,
            },
            presets: presets(takes()),
        }
    }

    const ready: Flow = {
        source: { source: "listed", devices: [chosen], chosen },
        folder: {
            folder: "known",
            path: "~/Pictures/iPhone",
            frozen: true,
            lastImport: Date.parse("2026-03-04T18:00:00Z") / 1000,
            free: 500 * GB,
            network: false,
            // The default naming, as the help says a new folder starts with.
            layout: "{taken:%Y-%m-%d_%H-%M-%S}_{name}",
            example: "2026-09-02_15-04-11_IMG_0001.HEIC",
            takes: EVERYTHING,
        },
        roll: null,
        run: null,
        range: { range: "everything" },
        favoritesOnly: false,
        presets: [],
        updates: { check: true, newer: null },
    }

    // The stills that start somewhere other than ready.
    const trusting = {
        state: "waiting",
        udid: chosen.udid,
        need: { need: "trust" },
    } as const
    const starts: Record<string, Flow> = {
        // The first time: the iPhone asks to trust this computer, no folder yet.
        trust: {
            ...ready,
            source: { source: "listed", devices: [trusting], chosen: trusting },
            folder: { folder: "unset", suggested: "~/Pictures/iPhone" },
            roll: null,
        },
        // The iPhone talks to us; no folder yet.
        folder: {
            ...ready,
            folder: { folder: "unset", suggested: "~/Pictures/iPhone" },
            roll: null,
        },
    }

    let flow = (still !== null && starts[still]) || ready
    if (flow === ready) flow = { ...flow, ...read() }

    // A folder that leaves the Hidden album on the iPhone is shown no photo
    // while the camera roll is counted, as in Rust: any could be a hidden one.
    // No date range has a count until the camera roll is read.
    function counting(share: number): Flow {
        return {
            ...flow,
            presets: flow.presets.map((preset) => ({ ...preset, items: null })),
            roll: {
                roll: "reading",
                // In this sample the camera folder finishes halfway through.
                phase:
                    share < 0.5
                        ? "counting"
                        : share < 0.75
                          ? "reading-photos"
                          : "checking-edits",
                seen: Math.round(files.length * Math.min(share * 2, 1)),
                latest: null,
                failed: null,
            },
            run: null,
        }
    }

    function copying(
        share: number,
        batch: Batch,
    ): Extract<Run, { run: "copying" }> {
        const latest = print(
            landed[Math.floor(share * landed.length)] ?? "forest",
        )
        return {
            run: "copying",
            done: Math.round(batch.files * share),
            total: batch.files,
            bytes: batch.bytes * share,
            totalBytes: batch.bytes,
            // Rust has no rate to quote at first.
            eta: share < 0.05 ? null : (batch.bytes * (1 - share)) / RATE,
            latest,
        }
    }

    /** Only the files that landed enter the demo folder's history. */
    function finished(imported: number, stopped: boolean): Flow {
        for (const file of selected.slice(0, imported)) file.copied = true
        return {
            ...flow,
            // As Rust: the folder now holds what landed, so less is new, and
            // it last took something now.
            ...read(),
            folder:
                flow.folder.folder === "known" && imported > 0
                    ? {
                          ...flow.folder,
                          lastImport: Math.floor(Date.now() / 1000),
                      }
                    : flow.folder,
            run: {
                run: "finished",
                imported,
                bytes: (batch.bytes * imported) / Math.max(batch.files, 1),
                seconds: Math.round(
                    (batch.bytes * imported) / Math.max(batch.files, 1) / RATE,
                ),
                end: stopped ? "stopped" : "done",
                trouble: null,
                newest: imported ? batch.newest : [],
                udid: chosen.udid,
                name: chosen.name,
                details: `Rollport on the web, iPhone with iOS ${chosen.version}\nImported: ${imported}\n`,
            },
        }
    }

    const tell = (message: DemoMessage) =>
        window.parent.postMessage(message, "*")

    // --- The Tauri IPC the app's @tauri-apps/api reaches for.

    let next = 1
    const callbacks = new Map<number, Listener>()
    const listeners: number[] = []

    function publish(next: Flow) {
        flow = next
        for (const id of listeners)
            callbacks.get(id)?.({ event: "flow", id, payload: flow })
    }

    // The page around the demo follows the app's tint: the photo in front,
    // blurred, in a wrapper with a mask (Sync.svelte). Read from the app's own
    // markup, so it changes when the app's tint does, not before. The newest
    // tint is the last one: an old one stays a moment while it fades out.
    let tinted: string | null = null
    new MutationObserver(() => {
        const images = document.querySelectorAll('[style*="mask-image"] img')
        const name =
            images[images.length - 1]?.getAttribute("src")?.split("/").pop() ??
            null
        if (name && name !== tinted) {
            tinted = name
            tell({ rollport: "photo", name })
        }
    }).observe(document.documentElement, { childList: true, subtree: true })

    // One timer at a time: whatever runs now is the only thing that will publish.
    let timer: ReturnType<typeof setTimeout> | undefined
    const stop = () => clearTimeout(timer)
    const later = (ms: number, then: () => void) => {
        stop()
        timer = setTimeout(then, ms)
    }

    /** Plays `ms` of something, publishing a flow each `step` ms. */
    function play(
        ms: number,
        step: number,
        at: (share: number) => Flow,
        then: () => void,
    ) {
        const start = performance.now()
        const tick = () => {
            const share = Math.min((performance.now() - start) / ms, 1)
            publish(at(share))
            if (share < 1) later(step, tick)
            else then()
        }
        tick()
    }

    /** What the running import copies, fixed as it starts, as in Rust. */
    let selected = current()
    let batch = tally(selected)

    function startImport() {
        selected = current()
        batch = tally(selected)
        if (batch.files === 0) return
        play(
            IMPORT_MS,
            100,
            (share) => ({ ...flow, run: copying(share, batch) }),
            () => publish(finished(batch.files, false)),
        )
    }

    function rescan() {
        play(COUNT_MS, 80, counting, () => {
            publish({ ...flow, ...read() })
        })
    }

    /** The roll's new files and both menus again, for what the visitor chose; not mid-import. */
    function recount() {
        if (flow.run?.run === "copying" || flow.roll?.roll !== "done")
            return publish(flow)
        publish({ ...flow, run: null, ...read() })
    }

    /** The suggested folder, then the camera roll read into it. */
    function chooseSuggested() {
        if (flow.folder.folder !== "unset") return
        publish({ ...flow, folder: ready.folder })
        rescan()
    }

    let asked = false
    // What the Tauri API itself sends.
    const plugins: Record<string, (args: Record<string, unknown>) => unknown> =
        {
            "plugin:event|listen": (args) => {
                if (args["event"] === "flow")
                    listeners.push(args["handler"] as number)
                return next++
            },
        }

    // Every command the app sends, with its own arguments.
    const commands: { [C in keyof Commands]: (args: Commands[C]) => unknown } =
        {
            flow: () => {
                // The still scripts/demo.ts drew while the app loaded: the
                // app draws this same screen in the next frame.
                // It goes once its photos are in (scripts/demo.ts), so the
                // app's photos are cached and its prints are never blank.
                const first = document.querySelector("[data-first]")
                const shown = (window as { __stillShown?: Promise<void> })
                    .__stillShown
                if (first)
                    void (shown ?? Promise.resolve()).then(() =>
                        requestAnimationFrame(() =>
                            requestAnimationFrame(() => first.remove()),
                        ),
                    )
                // Once the app has its first flow, a still goes to its screen.
                if (still !== null && !asked) {
                    asked = true
                    setTimeout(jump, 150)
                }
                return flow
            },
            start_import: () => startImport(),
            cancel_import: () => {
                stop()
                const run = flow.run
                const imported = run?.run === "copying" ? run.done : 0
                publish(finished(imported, true))
            },
            rescan: () => rescan(),
            // Rust counts again for the new range or kinds; so does this.
            // The tick is kept for this visit only.
            set_update_check: ({ check }) => {
                publish({ ...flow, updates: { ...flow.updates, check } })
            },
            // Refused during a copy, as in Rust: the copy owns its settings.
            set_range: ({ range }) => {
                if (flow.run?.run === "copying") return publish(flow)
                flow = { ...flow, range }
                recount()
            },
            set_favorites_only: ({ enabled }) => {
                if (flow.run?.run === "copying") return publish(flow)
                flow = { ...flow, favoritesOnly: enabled }
                recount()
            },
            // A list that takes nothing is refused, and the menu shows the
            // list it had, as in Rust.
            set_takes: ({ takes }) => {
                if (flow.folder.folder !== "known") return
                const any = takes.some(
                    (kind) => kind !== "liveVideos" && kind !== "hidden",
                )
                if (!any || flow.run?.run === "copying") return publish(flow)
                flow = { ...flow, folder: { ...flow.folder, takes } }
                recount()
            },
            // The demo has no newer version, and the page its own size.
            install_update: () => null,
            cancel_update: () => null,
            zoom: () => null,
            // The page cannot open a folder picker, Finder, or a second
            // iPhone: choosing a folder takes the suggested one, as its
            // button does, and the rest does nothing.
            use_suggested_destination: () => chooseSuggested(),
            choose_destination: () => chooseSuggested(),
            reveal_destination: () => null,
            // The help is this site: the demo sits in /demo/, the help beside it.
            show_help: ({ page, section }) =>
                open(
                    page === "troubleshooting"
                        ? `../help/troubleshooting${section ? `#${section}` : ""}`
                        : "../help",
                    "_top",
                ),
            choose_device: () => null,
            // The demo's folder has imported, so its naming is frozen, as in Rust.
            set_layout: () => {
                throw "Files here are already named this way."
            },
        }

    const internals = {
        metadata: {
            currentWindow: { label: "main" },
            currentWebview: { windowLabel: "main", label: "main" },
        },
        transformCallback(callback: Listener) {
            const id = next++
            callbacks.set(id, callback)
            return id
        },
        // The sample photos sit beside the demo page.
        convertFileSrc: (path: string) => `photos/${path.split("/").pop()}`,
        async invoke(command: string, args: Record<string, unknown> = {}) {
            const answer =
                plugins[command] ??
                (commands[command as keyof Commands] as
                    ((args: Record<string, unknown>) => unknown) | undefined)
            return answer?.(args) ?? null
        },
    }

    Object.assign(window, {
        // Chromium can crash on a view transition inside the scaled frame
        // on the home page and in the README recorder.
        __ROLLPORT_NO_TRANSITIONS__: window !== window.top,
        __TAURI_INTERNALS__: internals,
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
    })

    // A still jumps to its screen and stays. The app fills its prints from
    // the new photos on ready, so importing and done start from ready; the
    // photo "just landed" is one the app already shows, so nothing moves.
    const jumps: Record<string, () => void> = {
        importing: () =>
            publish({
                ...flow,
                run: { ...copying(0.63, batch), latest: print("sunset") },
            }),
        done: () => publish(finished(TOTAL, false)),
    }
    function jump() {
        jumps[still ?? ""]?.()
        // scripts/demo.ts waits for this, past the app's own screen change.
        // Its own timer: `later` keeps one, which a command the app sends
        // meanwhile would cancel, and the build then waits in vain.
        setTimeout(() => Object.assign(window, { __settled: true }), 700)
    }
}
