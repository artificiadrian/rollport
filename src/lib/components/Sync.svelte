<script lang="ts">
    import { convertFileSrc } from "@tauri-apps/api/core"
    import { BitsConfig, Dialog } from "bits-ui"
    import { linear } from "svelte/easing"
    import { Tween, prefersReducedMotion } from "svelte/motion"
    import { untrack } from "svelte"
    import { SvelteMap } from "svelte/reactivity"
    import { fade, fly } from "svelte/transition"
    import LoaderCircle from "@lucide/svelte/icons/loader-circle"
    import ArrowDownToLine from "@lucide/svelte/icons/arrow-down-to-line"
    import ArrowRight from "@lucide/svelte/icons/arrow-right"
    import Check from "@lucide/svelte/icons/check"
    import ChevronDown from "@lucide/svelte/icons/chevron-down"
    import CircleHelp from "@lucide/svelte/icons/circle-help"
    import FolderIcon from "@lucide/svelte/icons/folder"
    import FolderOpen from "@lucide/svelte/icons/folder-open"
    import ImageIcon from "@lucide/svelte/icons/image"
    import { ICONS } from "../icons"
    import RotateCw from "@lucide/svelte/icons/rotate-cw"
    import SlidersHorizontal from "@lucide/svelte/icons/sliders-horizontal"
    import Smartphone from "@lucide/svelte/icons/smartphone"
    import Pause from "@lucide/svelte/icons/pause"
    import Unplug from "@lucide/svelte/icons/unplug"
    import TriangleAlert from "@lucide/svelte/icons/triangle-alert"
    import HardDrive from "@lucide/svelte/icons/hard-drive"
    import Button from "./Button.svelte"
    import { fitText } from "../fit"
    import Footer from "./Footer.svelte"
    import HelpLink from "./HelpLink.svelte"
    import Menu from "./Menu.svelte"
    import Options from "./Options.svelte"
    import Prompt from "./Prompt.svelte"
    import Reason from "./Reason.svelte"
    import {
        ICLOUD,
        SCAN,
        count,
        linux,
        mac,
        type Badge,
        places,
        size,
        summary,
        prints,
        tell,
        type Device,
        type Flow,
        type Folder,
        type Screen,
    } from "../flow"

    // The screen every run after the first opens on: where from, where to,
    // and one thing in the middle — how many are new, how far the copy is,
    // what it did, or that there is nothing to do.
    let {
        view,
        flow,
        folder,
    }: {
        view: Exclude<Screen, { screen: "setup" }>
        flow: Flow
        /// `flow.folder`, known: this screen is only drawn with one.
        folder: Extract<Folder, { folder: "known" }>
    } = $props()

    /// On every report, as a run that went well can still be wrong.
    let copied = $state(false)

    function copyDetails() {
        if (flow.run?.run !== "finished") return
        navigator.clipboard
            .writeText(flow.run.details)
            .then(() => {
                copied = true
                setTimeout(() => (copied = false), 2000)
            })
            .catch((e) => console.error("copy details", e))
    }

    /// The phone the window is about, ready or not.
    const shown = $derived(
        flow.source.source === "listed" ? flow.source.chosen : null,
    )

    /// The phone the pill names, once it talks to us. Until then the pill
    /// says what it waits for, dashed.
    const chosen = $derived(shown?.state === "ready" ? shown : null)

    /// A phone not ready has no name yet. In the menu, the end of its udid
    /// tells two apart; the pill says only "iPhone".
    const named = (device: Device) =>
        device.state === "ready"
            ? device.name
            : `iPhone ${device.udid.slice(-4)}`

    /// The phone pill while there is no phone to name.
    const UNSEEN = {
        unavailable: "Cannot see iPhones",
        missing: "Connect your iPhone",
        listed: "iPhone",
    }

    /// The folder pill's text, from whole to shortest. Made from the path
    /// alone, a string, so a flow event with the same folder does not fit
    /// the pill again.
    const path = $derived(folder.path)
    const names = $derived(places(path))

    const devices = $derived(
        flow.source.source === "listed" ? flow.source.devices : [],
    )

    const photos = $derived(prints(flow, view))

    /// Options is open. How the window looks, so it is this screen's to keep.
    let options = $state(false)

    /// Start the import. Options close, so they do not come back by
    /// themselves when the run is over. The prints start as the ones drawn.
    function start() {
        options = false
        dealt = [...pictures]
        // Kept for the prints carried over, which name a print without a
        // thumbnail; the rest go.
        for (const key of landed.keys())
            if (!dealt.includes(key)) landed.delete(key)
        oldest = 2
        tell("start_import")
    }

    /// The screen's main button can be pressed: Import, Continue, or Check
    /// again on a report.
    const main = $derived(
        view.screen === "ready"
            ? view.blocked
                ? null
                : start
            : view.screen === "done" && view.next === "continue"
              ? start
              : (view.screen === "done" && view.next === "rescan") ||
                  (view.screen === "prompt" && view.said.again)
                ? () => tell("rescan")
                : null,
    )

    function shortcut(event: KeyboardEvent) {
        // A pattern being typed has not been given to Rust yet, and ⌘⏎ would
        // start the import with the layout the field is about to replace.
        if (event.target instanceof HTMLInputElement) return

        // ⌘ on a Mac, Ctrl on the machines this also runs on.
        if (!(mac ? event.metaKey : event.ctrlKey)) return

        // The screen's main button, when it shows one.
        if (event.key === "Enter" && main) {
            event.preventDefault()
            main()
        }

        // The one thing you want the keyboard for while a copy runs.
        if (event.key === "." && busy) {
            event.preventDefault()
            tell("cancel_import")
        }
    }

    const thumb = (path: string) => convertFileSrc(path, "thumb")

    // The prints once the import starts, by place: front, left, right. They
    // begin as the ready screen's, and while files land one is dealt onto the
    // front every so often, at a pace a person can look at rather than the
    // pace of the copy. What lands in between is not shown; the count says it.
    let dealt = $state<(string | undefined)[]>([])

    /// The side holding the older print, which is the next to go.
    let oldest: 1 | 2 = 2

    /// How often a print is dealt: time to see each photo, with the fan at
    /// rest about two thirds of it (a deal takes 350 ms).
    const DEAL = 1000

    /// The prints' photos, by place: front, left, right. A print without
    /// one, or whose thumbnail will not load, is drawn as paper. Counting,
    /// the import and its report show what was dealt; any other screen, its
    /// own.
    const pictures = $derived.by(() => {
        // Rust withholds the latest photo when Hidden is off or Only
        // favorites is on. Earlier prints are just as uncertain.
        if (view.screen === "counting" && !photos.latest) return []
        const dealing = ["counting", "importing", "done"].includes(view.screen)
        return dealing && dealt.some(Boolean)
            ? dealt
            : photos.still.map(({ key }) => key)
    })

    /// What each print is and is called, for one with no photo of its own.
    /// A photo dealt during an import is a photo, named by its path.
    const printed = $derived(
        new Map(photos.still.map((print) => [print.key, print])),
    )

    /// The same for the prints dealt during an import, kept while they are
    /// in the fan.
    const landed = new SvelteMap<string, (typeof photos.still)[number]>()

    /// Each picture's width over its height once it has loaded, or "broken"
    /// when the phone has no thumbnail for it. Missing while it is on its way.
    /// A print takes its photo's shape; until then, and with no photo, it is
    /// paper. Forgotten with the window.
    let seen = $state<Record<string, number | "broken">>({})

    /// The phone the window is about, and the last that was there.
    const udid = $derived(shown?.udid ?? null)
    let last: string | null = null

    // A phone that answers again may have the thumbnails that failed while
    // none did. Another phone's prints are not this one's to keep.
    $effect(() => {
        if (udid === null) return
        // Untracked, so a thumbnail measured does not run this again.
        untrack(() => {
            for (const key in seen) if (seen[key] === "broken") delete seen[key]
        })
        if (last !== null && last !== udid) dealt = []
        last = udid
    })

    // A screen that shows the roll's own prints ends what a run or a count
    // dealt: counting after Up to date starts from paper, not from the last
    // run's photos.
    $effect(() => {
        if (current === "ready" || current === "current")
            untrack(() => {
                if (dealt.length) dealt = []
            })
    })

    /// A print is waiting while its photo is on its way, or while the camera
    /// roll is still being read and no photo has been dealt to it yet.
    function waiting(url: string | undefined) {
        return url ? seen[url] === undefined : view.screen === "counting"
    }
    const PAPER = 3 / 4

    /// The front print's box; the side prints are smaller.
    const FRONT = 140

    // The fan, back to front: a card each side, tilted from a pivot below the
    // stack, and the newest upright in front. `side` is -1, 1, or 0 for front.
    const FAN = [
        { index: 1, side: -1, turn: -11, box: 116 },
        { index: 2, side: 1, turn: 11, box: 116 },
        // A little off true, as a print dropped on a table lands.
        { index: 0, side: 0, turn: -2, box: FRONT },
    ]

    /// How much of a side print shows past the front one. The rest tucks
    /// under it, so the three always read as one stack, whatever their shapes.
    const SHOWN = 0.55

    /// How far a side print sits from the middle: its inner part under the
    /// front print, the rest showing.
    function shift(card: (typeof FAN)[number], width: number) {
        if (card.side === 0) return 0

        const front = fit(pictures[0], FRONT).width

        return card.side * (front / 2 + width * (SHOWN - 1 / 2))
    }

    function shapeOf(url: string, image: HTMLImageElement) {
        seen[url] = image.naturalWidth / Math.max(image.naturalHeight, 1)
    }

    /// Load and measure a picture before it is dealt, so its print lands in
    /// its own shape. One with no thumbnail is dealt all the same, as paper.
    async function measure(url: string) {
        if (seen[url] !== undefined) return

        const image = new Image()
        image.src = thumb(url)

        try {
            await image.decode()
            shapeOf(url, image)
        } catch {
            // No thumbnail: the print stays paper.
            seen[url] = "broken"
        }
    }

    function deal(picture: string) {
        if (dealt.includes(picture)) return

        const next = [dealt[0], dealt[1], dealt[2]]

        if (next[0] === undefined) {
            next[0] = picture
        } else {
            // The front print takes the place of the oldest side one, so no
            // print crosses the stack to get where it is going.
            const out =
                next[1] === undefined ? 1 : next[2] === undefined ? 2 : oldest

            next[out] = next[0]
            next[0] = picture
            oldest = out === 1 ? 2 : 1
        }

        dealt = next
        for (const key of landed.keys())
            if (!next.includes(key)) landed.delete(key)
    }

    /// A deal is on its way. The next tick waits for it rather than asking
    /// the phone for the same thumbnail twice, and prints land in order.
    let dealing = false

    /// Something is landing or being found. A boolean, so the timer below
    /// is not restarted each time the latest photo changes.
    const moving = $derived(photos.latest !== null)

    $effect(() => {
        if (!moving || still) return
        const timer = setInterval(() => {
            const print = photos.latest
            const picture = print?.key

            if (!print || !picture || dealing || dealt.includes(picture)) return

            landed.set(picture, print)
            dealing = true
            void measure(picture)
                .then(() => deal(picture))
                .finally(() => (dealing = false))
        }, DEAL)

        return () => clearInterval(timer)
    })

    /// A print's size: its photo's shape, as large as fits a square box.
    /// Panoramas and tall screenshots are held to 2:1, or they would be slivers.
    function fit(url: string | undefined, box: number) {
        const known = url ? seen[url] : undefined
        const measured = typeof known === "number" ? known : PAPER
        const shape = Math.min(Math.max(measured, 1 / 2), 2)

        return shape >= 1
            ? { width: box, height: box / shape }
            : { width: box * shape, height: box }
    }

    const still = $derived(prefersReducedMotion.current)

    // While the camera roll is counted, the walk reports every hundred files.
    // The number runs up to each report over the time the last one took, so
    // it counts rather than jumps, and reaches it about when the next arrives.
    const found = new Tween(0, { easing: linear })
    let reported = { found: 0, at: 0 }
    $effect(() => {
        if (view.screen !== "counting") return
        const at = performance.now()
        const counting = view.found > reported.found && !still
        found.set(view.found, {
            duration: counting ? Math.min(at - reported.at, 300) : 0,
        })
        reported = { found: view.found, at }
    })

    // The screen is laid out from the top of the stage and moved down by half
    // of the room under it. Measured as soon as a new screen is drawn, so the
    // view transition's picture of it is taken where it will stay; and again
    // when the stage or the screen change size on their own (fonts, zoom).
    // Placed before it may glide, so the window does not open with a slide.
    let stage = $state(0)
    let block = $state(0)
    let placed = $state(false)

    /// The screen's name: the centring is measured again when it changes,
    /// and when the stage or the screen change size.
    const current = $derived(view.screen)

    function center(screen: HTMLElement) {
        const frame = requestAnimationFrame(() => (placed = true))

        $effect(() => {
            void current
            void stage
            void block
            const room = (screen.parentElement?.clientHeight ?? 0) - 28
            const lift = Math.max(0, (room - screen.offsetHeight) / 2)
            screen.style.transform = `translateY(${lift}px)`
        })

        return () => cancelAnimationFrame(frame)
    }

    // Nothing about the route can change while files are moving along it.
    const busy = $derived(view.screen === "importing")

    /// A menu whenever there is another phone to choose, so a phone that never
    /// gets ready can be left for one that is.
    const menu = $derived(
        !busy && devices.some((device) => device.udid !== shown?.udid),
    )

    // Frosted over the photo's tint (glass, in design.css).
    const pill =
        "glass flex h-8 max-w-48 items-center gap-2 rounded-full px-3 font-medium"

    /// The phone pill while it waits for a phone that will fill it in.
    const dashed = "border-dashed! border-edge! bg-transparent! text-muted"

    /// The shortcuts, as a screen reader is told them, and as the tooltips
    /// show them.
    const enter = mac ? "Meta+Enter" : "Control+Enter"
    const period = mac ? "Meta+." : "Control+."
    const shownEnter = mac ? "⌘⏎" : "Ctrl+Enter"
    const shownPeriod = mac ? "⌘." : "Ctrl+."

    /// Each badge's mark and colour. A full disk is not a failure: its own
    /// shape, not only another colour.
    const BADGES: Record<
        Badge,
        {
            icon: typeof Check
            tone: string
            size: number
            stroke: number
            fill?: string
        }
    > = {
        done: { icon: Check, tone: "bg-ink text-canvas", size: 18, stroke: 3 },
        stopped: {
            icon: Pause,
            tone: "bg-ink text-canvas",
            size: 14,
            stroke: 0,
            fill: "currentColor",
        },
        unplugged: {
            icon: Unplug,
            tone: "bg-ink text-canvas",
            size: 17,
            stroke: 2.5,
        },
        full: {
            icon: HardDrive,
            tone: "bg-orange-9 text-white",
            size: 17,
            stroke: 2.5,
        },
        trouble: {
            icon: TriangleAlert,
            tone: "bg-tomato-9 text-white",
            size: 17,
            stroke: 2.5,
        },
    }

    const hero =
        "mt-3 text-6xl font-bold tracking-tight tabular-nums dark:[text-shadow:0_2px_18px_rgb(0_0_0/0.35)]"

    const heading = "mt-3 text-2xl font-semibold"
</script>

{#snippet phone(name: string)}
    <Smartphone size={14} class="shrink-0 text-muted" aria-hidden="true" />
    <span class="truncate">{name}</span>
{/snippet}

<div class="relative flex min-h-0 grow flex-col overflow-hidden">
    <!-- The front photo, blurred past recognising, tints the window: the
         space around the prints is theirs, not an empty floor. It follows
         the front print, so while importing it changes with each deal. -->
    {#if pictures[0] && seen[pictures[0]] !== "broken"}
        {#key pictures[0]}
            <!-- The wrapper fades; the blurred picture inside stays on its own
                 layer throughout. Fading the blurred picture itself made
                 WebKit redraw it brighter the moment the fade ended. -->
            <div
                aria-hidden="true"
                transition:fade={{ duration: still ? 0 : 600 }}
                class="pointer-events-none absolute inset-0 opacity-20 dark:opacity-25 plain:hidden"
                style="will-change: opacity; mask-image: linear-gradient(to bottom, transparent 0%, black 22%, black 42%, transparent 85%)"
            >
                <img
                    src={thumb(pictures[0])}
                    alt=""
                    class="absolute -inset-16 h-[calc(100%+8rem)] w-[calc(100%+8rem)] max-w-none object-cover blur-[60px] saturate-150"
                    style="transform: translateZ(0)"
                />
            </div>
        {/key}
    {/if}

    <!-- Where from and where to. Each end is the place to change it. -->
    <div
        class="relative flex items-center justify-center gap-2 px-6 pt-3 {busy
            ? 'text-muted'
            : ''}"
        inert={options}
    >
        <!-- Dashed while it waits: it will fill in by itself. With a phone to
             choose other than the one shown, the pill is a menu of them. -->
        {#if menu}
            <Menu
                value={shown?.udid ?? ""}
                items={devices.map((device) => ({
                    value: device.udid,
                    label: named(device),
                    detail:
                        device.state === "ready"
                            ? `iOS ${device.version}`
                            : "Not ready",
                }))}
                onchoose={(udid) => tell("choose_device", { udid })}
                label="iPhone to import from"
                class="btn-glass {pill} {chosen ? '' : dashed}"
            >
                {@render phone(chosen?.name ?? UNSEEN.listed)}
                <ChevronDown
                    size={12}
                    class="shrink-0 text-muted"
                    aria-hidden="true"
                />
            </Menu>
        {:else}
            <span class="{pill} {chosen ? '' : dashed}">
                {@render phone(chosen?.name ?? UNSEEN[flow.source.source])}
            </span>
        {/if}

        <ArrowRight size={14} class="shrink-0 text-faint" aria-hidden="true" />

        <button
            type="button"
            disabled={busy}
            onclick={() => tell("choose_destination")}
            title={busy ? path : `${path}\nChoose another folder`}
            aria-label={busy ? `Importing into ${path}` : undefined}
            class="btn-glass {pill}"
        >
            <FolderIcon
                size={14}
                class="shrink-0 text-muted"
                aria-hidden="true"
            />
            <span class="truncate" {@attach fitText(names)}></span>
        </button>
    </div>

    <!-- Each screen sits in the middle of the room below the pills. It is laid
         out from the top, 28 px under the pills, and moved down by half of
         the room left, so a new screen or a warning glides there rather than
         jumps; with reduced motion it is placed at once. A screen too tall
         for that takes room from the 28 px. The prints also slide between
         screens in a view transition. -->
    <div
        data-stage
        tabindex="-1"
        inert={options}
        bind:clientHeight={stage}
        class="relative flex grow flex-col items-center px-8 text-center outline-none"
    >
        <div class="min-h-6 shrink-1 grow-0 basis-[28px]"></div>
        <div
            {@attach center}
            bind:clientHeight={block}
            data-screen
            class={[
                "flex w-full shrink-0 flex-col items-center [view-transition-name:screen]",
                placed &&
                    "motion-safe:transition-transform motion-safe:duration-250 motion-safe:ease-out",
            ]}
        >
            <div class="flex w-full shrink-0 flex-col items-center">
                {#if view.screen === "prompt"}
                    <Prompt said={view.said} />
                {:else}
                    <!-- A few prints, fanned like a hand of cards: this is a photo
                 tool before it is a number. Without a photo, a print is drawn
                 as paper, not as a grey box that passes for one. Keyed by
                 picture, so a print that stays slides to its new place, a new
                 one is dealt in from above, and one leaving fades. -->
                    <div
                        class="relative h-[164px] w-[340px] [view-transition-name:prints]"
                        aria-hidden="true"
                        data-art
                    >
                        <!-- Back to front, each keyed by its picture so it keeps its element
     when it moves to another place in the fan. -->
                        {#each FAN as card (pictures[card.index] ?? `paper-${card.index}`)}
                            {@const url = pictures[card.index]}
                            {@const size = fit(url, card.box)}
                            <div
                                in:fly={{ y: -28, duration: still ? 0 : 350 }}
                                out:fade={{ duration: still ? 0 : 250 }}
                                class="absolute bottom-3 left-1/2 rounded-lg border border-edge bg-canvas p-[5px]
                            transition-[width,height,transform] duration-300 ease-out motion-reduce:transition-none
                            {card.index === 0
                                    ? 'shadow-[0_14px_30px_-6px_rgb(0_0_0/0.28)] dark:shadow-[0_16px_34px_-6px_rgb(0_0_0/0.6)]'
                                    : 'shadow-[0_6px_16px_-4px_rgb(0_0_0/0.2)] dark:shadow-[0_8px_20px_-4px_rgb(0_0_0/0.5)]'}"
                                style="width: {size.width +
                                    12}px; height: {size.height +
                                    12}px; transform-origin: 50% 160%; transform: translateX(-50%) translateX({shift(
                                    card,
                                    size.width,
                                )}px) rotate({card.turn}deg)"
                            >
                                <!-- Paper first, the photo over it once it has loaded. Paper
                             shimmers while a photo is on its way, and names the file
                             when the phone has no thumbnail for it. -->
                                <div
                                    class="grid h-full place-items-center overflow-hidden rounded border border-line
                                {waiting(url)
                                        ? 'animate-shimmer bg-[linear-gradient(100deg,transparent_30%,var(--element)_50%,transparent_70%)] bg-[length:250%_100%] motion-reduce:animate-none'
                                        : ''}"
                                >
                                    {#if url && seen[url] === "broken"}
                                        {@const print =
                                            printed.get(url) ?? landed.get(url)}
                                        {@const name =
                                            print?.name ??
                                            url.split("/").pop() ??
                                            ""}
                                        {@const dot = name.lastIndexOf(".")}
                                        {@const Icon =
                                            ICONS[print?.kind ?? "photos"]}
                                        <!-- What it is, and its name in two lines at most,
                                             broken before the extension. -->
                                        <span
                                            class="flex flex-col items-center gap-2"
                                        >
                                            <Icon
                                                size={card.index === 0
                                                    ? 28
                                                    : 22}
                                                strokeWidth={1.25}
                                                class="text-faint"
                                            />
                                            <span
                                                class="line-clamp-2 max-w-full px-2 text-center font-mono text-[10px] text-muted"
                                            >
                                                {dot > 0
                                                    ? name.slice(0, dot)
                                                    : name}<wbr />{dot > 0
                                                    ? name.slice(dot)
                                                    : ""}
                                            </span>
                                        </span>
                                    {:else if card.index === 0 && !waiting(url)}
                                        <ImageIcon
                                            size={28}
                                            strokeWidth={1.25}
                                            class="text-faint"
                                        />
                                    {/if}
                                </div>
                                {#if url && seen[url] !== "broken"}
                                    <img
                                        src={thumb(url)}
                                        alt=""
                                        onload={(event) =>
                                            shapeOf(
                                                url,
                                                event.currentTarget as HTMLImageElement,
                                            )}
                                        onerror={() => (seen[url] = "broken")}
                                        class="absolute inset-[5px] h-[calc(100%-10px)] w-[calc(100%-10px)] rounded-sm object-cover transition-opacity duration-200 motion-reduce:transition-none
                                    {seen[url] === undefined
                                            ? 'opacity-0'
                                            : 'opacity-100'}"
                                    />
                                {/if}

                                <!-- What happened, pinned to the front print's corner. -->
                                {#if card.index === 0 && (view.screen === "current" || view.screen === "done")}
                                    {@const badge = BADGES[view.badge]}
                                    <span
                                        class="absolute -right-4 -bottom-4 grid size-10 place-items-center rounded-full border-3 border-canvas {badge.tone}"
                                    >
                                        <badge.icon
                                            size={badge.size}
                                            strokeWidth={badge.stroke}
                                            fill={badge.fill}
                                        />
                                    </span>
                                {/if}
                            </div>
                        {/each}
                    </div>
                    {#if view.screen === "ready"}
                        <h1 class={hero}>
                            {count(view.items)}
                            <span class="sr-only">to import</span>
                        </h1>
                        <p class="mt-2 text-lg font-medium">
                            {size(view.bytes)} to import
                        </p>
                        {#key view.details}
                            <p
                                class="mt-2 text-muted"
                                in:fade={{ duration: still ? 0 : 200 }}
                            >
                                {view.details}
                            </p>
                        {/key}

                        <Button
                            variant="main"
                            size="large"
                            onclick={start}
                            disabled={view.blocked}
                            title={`Import (${shownEnter})`}
                            aria-keyshortcuts={enter}
                            class="mt-6 disabled:opacity-50"
                        >
                            <ArrowDownToLine
                                size={16}
                                strokeWidth={2}
                                aria-hidden="true"
                            />
                            Import {count(view.items)}
                        </Button>
                    {:else if view.screen === "counting"}
                        <h1>
                            <span class="{hero} block text-muted">
                                {count(Math.round(found.current))}
                            </span>
                            <span class="mt-2 block text-lg font-medium">
                                files found
                            </span>
                        </h1>
                        <!-- Take the space of the Import button so nothing jumps. -->
                        <p
                            class="mt-6 flex h-11 items-center gap-2 text-sm text-muted"
                        >
                            <LoaderCircle
                                size={14}
                                strokeWidth={2.5}
                                class="animate-spin motion-reduce:animate-none"
                                aria-hidden="true"
                            />
                            {SCAN[view.phase]}
                        </p>
                    {:else if view.screen === "importing"}
                        <h1 class={hero}>
                            <span class="sr-only">Import progress</span>
                            {view.percent}%
                        </h1>
                        <p class="mt-2 text-lg font-medium">{view.caption}</p>

                        <div
                            role="progressbar"
                            aria-label="Import"
                            aria-valuemin={0}
                            aria-valuemax={100}
                            aria-valuenow={view.percent}
                            aria-valuetext="{view.percent}%, {view.caption}"
                            class="mt-4 h-2 w-full overflow-hidden rounded-full bg-ink/12 forced-colors:border forced-colors:border-[CanvasText]"
                        >
                            <div
                                class="h-full rounded-full bg-ink transition-[width] duration-300 motion-reduce:transition-none forced-colors:bg-[CanvasText]"
                                style="width: {view.percent}%"
                            ></div>
                        </div>
                        <div
                            class="mt-2 flex w-full justify-between text-xs text-muted tabular-nums"
                        >
                            <span>{view.progress}</span>
                            <span>{view.left}</span>
                        </div>

                        <Button
                            variant="secondary"
                            data-action
                            onclick={() => tell("cancel_import")}
                            title={`Stop (${shownPeriod})`}
                            aria-keyshortcuts={period}
                            class="mt-6"
                        >
                            Stop
                        </Button>
                    {:else if view.screen === "done"}
                        <h1 class={heading}>{view.title}</h1>
                        <p
                            class="mt-2 text-sm text-balance whitespace-pre-line text-muted"
                        >
                            {view.detail}
                        </p>
                        {#if view.reason}
                            <Reason reason={view.reason} />
                        {/if}
                        {#if view.badge === "done"}
                            {@render icloud()}
                        {/if}
                        <div class="flex gap-2">
                            {#each view.links as link (link.label)}
                                <HelpLink
                                    page={link.page}
                                    section={link.section}
                                >
                                    {link.label}
                                </HelpLink>
                            {/each}
                            <HelpLink onclick={copyDetails}>
                                {copied ? "Copied" : "Copy details"}
                            </HelpLink>
                        </div>
                        <div class="mt-6 flex items-center gap-2">
                            {#if view.next === "continue" || view.next === "later" || view.next === "counting"}
                                <Button
                                    variant="main"
                                    onclick={start}
                                    disabled={view.next !== "continue"}
                                    class="disabled:opacity-50"
                                    title={`${view.button === "Import" ? "Import again" : "Import what is left"} (${shownEnter})`}
                                    aria-keyshortcuts={enter}
                                >
                                    {#if view.next === "counting"}
                                        <!-- The button waits on the read, so it
                                             turns while the phone is read. -->
                                        <LoaderCircle
                                            size={14}
                                            strokeWidth={2}
                                            class="animate-spin motion-reduce:animate-none"
                                            aria-hidden="true"
                                        />
                                    {:else}
                                        <ArrowDownToLine
                                            size={14}
                                            strokeWidth={2}
                                            aria-hidden="true"
                                        />
                                    {/if}
                                    {view.button}
                                </Button>
                            {:else if view.next === "rescan"}
                                <Button
                                    variant="main"
                                    onclick={() => tell("rescan")}
                                    title={`Check the camera roll again (${shownEnter})`}
                                    aria-keyshortcuts={enter}
                                >
                                    <RotateCw size={14} aria-hidden="true" />
                                    Check again
                                </Button>
                            {/if}
                            {@render reveal()}
                        </div>
                    {:else}
                        <h1 class={heading}>Up to date</h1>
                        <p
                            class="mt-2 text-sm text-balance whitespace-pre-line text-muted"
                        >
                            {view.detail}
                        </p>
                        <div class="mt-6 flex items-center gap-2">
                            <Button
                                variant="secondary"
                                data-action
                                disabled={view.blocked}
                                onclick={() => tell("rescan")}
                            >
                                <RotateCw size={14} aria-hidden="true" />
                                Check again
                            </Button>
                            {@render reveal()}
                        </div>
                        {@render icloud()}
                    {/if}
                {/if}
            </div>
            <div class="flex w-full flex-col items-center">
                {#if view.screen === "ready" && view.warning}
                    <!-- Said, not refused: it is their disk and their decision. -->
                    <!-- The icon sits in the text, so balanced lines centre with it. -->
                    <p
                        class="my-4 text-sm text-balance {view.warning.tone ===
                        'space'
                            ? 'font-medium text-orange-11'
                            : 'text-muted'}"
                    >
                        {#if view.warning.tone === "space"}
                            <HardDrive
                                size={16}
                                class="mr-1 inline align-[-3px]"
                                aria-hidden="true"
                            />
                        {/if}{view.warning.text}
                        {#if view.warning.again}
                            <button
                                type="button"
                                onclick={() => tell("rescan")}
                                class="rounded px-1 underline decoration-faint underline-offset-2 transition-colors hover:text-ink hover:decoration-current"
                            >
                                Check again
                            </button>
                        {/if}
                    </p>
                {/if}
            </div>
        </div>
    </div>
</div>

{#snippet icloud()}
    <button
        type="button"
        onclick={() =>
            tell("show_help", { page: "troubleshooting", section: "icloud" })}
        title="How to get iCloud originals"
        class="rounded px-1 text-xs text-muted underline-offset-2 transition-colors hover:text-ink hover:underline {view.screen ===
        'current'
            ? 'mt-4 flex min-h-6 items-center gap-1'
            : 'mt-2 underline decoration-faint hover:decoration-current'}"
    >
        {ICLOUD}
        {#if view.screen === "current"}
            <CircleHelp size={12} aria-hidden="true" />
        {/if}
    </button>
{/snippet}

<!-- The folder in the system's file browser: on every report and on Up to
     date. -->
{#snippet reveal()}
    <Button variant="secondary" onclick={() => tell("reveal_destination")}>
        <FolderOpen size={14} aria-hidden="true" />
        {mac
            ? "Show in Finder"
            : linux
              ? "Show in file manager"
              : "Show in Explorer"}
    </Button>
{/snippet}

<svelte:window onkeydown={shortcut} />

<!-- pl-7 matches the help button and its gap on the right, so a centred
     sentence centres on the window. -->
<Dialog.Root bind:open={options}>
    <Footer updates={flow.updates}>
        {#if view.screen === "importing"}
            <span class="grow pl-7 text-center">
                Stop keeps what is copied.
            </span>
        {:else if view.screen === "done"}
            <span
                class="flex grow items-center justify-center gap-2 pl-7 text-center"
            >
                {#if view.next === "reading"}
                    <!-- The prompts' spinner: the phone is being read. Continue
                     turns in its place when the report has one. -->
                    <LoaderCircle
                        size={12}
                        strokeWidth={2.5}
                        class="shrink-0 animate-spin text-ink motion-reduce:animate-none"
                        aria-hidden="true"
                    />
                {/if}
                <span>
                    {view.after}
                    {#if view.other}
                        {@const other = view.other}
                        <!-- Picking it in the phone pill does the same: the report
                         gives way, and its phone's files wait in the folder. -->
                        <button
                            type="button"
                            onclick={() =>
                                tell("choose_device", { udid: other.udid })}
                            class="rounded underline decoration-faint underline-offset-2 transition-colors hover:text-ink hover:decoration-current"
                        >
                            use {other.name}
                        </button>.
                    {/if}
                </span>
            </span>
        {:else}
            <Dialog.Trigger
                class="-ml-2 flex h-6 items-center gap-2 rounded-md px-2 font-medium text-ink transition-colors hover:bg-element active:bg-fill"
            >
                <SlidersHorizontal size={14} aria-hidden="true" />
                Options
                <ChevronDown
                    size={12}
                    aria-hidden="true"
                    class={options ? "rotate-180" : ""}
                />
            </Dialog.Trigger>
            <span class="grow truncate text-right">
                {summary(flow.range, folder.takes, flow.favoritesOnly)}
            </span>
        {/if}
    </Footer>

    <!-- The dialog keeps Tab inside Options even when a menu opens above it.
     Its named layers stay above the screen during a view transition. -->
    <Dialog.Portal>
        <Dialog.Overlay
            class="fixed inset-0 z-40 bg-canvas/70 transition-opacity duration-150 [view-transition-name:options-backdrop] data-ending-style:opacity-0 data-starting-style:opacity-0 motion-reduce:transition-none"
        />
        <!-- 8 px above the footer (h-12), and 12 px below the window top at most. -->
        <Dialog.Content
            class="fixed right-3 bottom-14 left-3 z-50 rounded-xl border border-line bg-canvas text-sm shadow-xl transition-[opacity,translate] duration-150 ease-out [view-transition-name:options] data-ending-style:translate-y-2 data-ending-style:opacity-0 data-starting-style:translate-y-2 data-starting-style:opacity-0 motion-reduce:transition-none"
        >
            <Dialog.Title class="sr-only">Options</Dialog.Title>
            <!-- The menus belong inside the dialog for screen readers, but
                 outside its scrolling area so they can open above the panel. -->
            <div
                class="max-h-[calc(100vh-var(--spacing)*17)] overflow-y-auto rounded-[inherit]"
            >
                <BitsConfig defaultPortalTo="[role=dialog]">
                    <Options
                        {folder}
                        range={flow.range}
                        favoritesOnly={flow.favoritesOnly}
                        presets={flow.presets}
                        roll={flow.roll?.roll === "done" ? flow.roll : null}
                    />
                </BitsConfig>
                <Dialog.Close
                    class="sr-only focus:not-sr-only focus:block focus:w-full focus:p-2 focus:-outline-offset-2!"
                >
                    Close options
                </Dialog.Close>
            </div>
        </Dialog.Content>
    </Dialog.Portal>
</Dialog.Root>
