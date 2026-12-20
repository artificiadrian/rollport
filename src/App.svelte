<script lang="ts">
    import { listen } from "@tauri-apps/api/event"
    import { getCurrentWebview } from "@tauri-apps/api/webview"
    import { BitsConfig } from "bits-ui"
    import { tick } from "svelte"
    import { prefersReducedMotion } from "svelte/motion"
    import { fade } from "svelte/transition"
    import FolderInput from "@lucide/svelte/icons/folder-input"
    import Setup from "./lib/components/Setup.svelte"
    import Sync from "./lib/components/Sync.svelte"
    import {
        ICLOUD,
        QUIET,
        SCAN,
        ask,
        count,
        mac,
        screen,
        size,
        tell,
        type Commands,
        type Flow,
    } from "./lib/flow"

    // Only ever replaced, never changed in place: the window keeps no truth
    // of its own.
    let flow = $state.raw<Flow>(QUIET)

    /// A flow has come from Rust. Until then QUIET is made up, and the first
    /// real screen lands without a transition from it.
    let arrived = false

    /// Where WebKitGTK aborts on a view transition; Rust says so before the
    /// page runs (lib.rs).
    const noTransitions =
        (window as { __ROLLPORT_NO_TRANSITIONS__?: boolean })
            .__ROLLPORT_NO_TRANSITIONS__ === true

    /// A folder is being dragged over the window. The whole window is the
    /// target: nobody drags a folder and then aims at a small rectangle.
    let dragging = $state(false)

    const view = $derived(screen(flow))

    /// A new flow. When it brings another screen, the browser animates the
    /// change: the prints slide to their new place and the rest cross-fades.
    /// Progress within a screen lands as it is, many times a second.
    function land(next: Flow) {
        if (!arrived) {
            arrived = true
            flow = next
            return
        }

        // A transition on its way lands the newest flow, not the one that
        // started it: a later one must not be undone by an earlier.
        if (pending) {
            pending = next
            return
        }

        const other = screen(next).screen !== view.screen
        if (
            !other ||
            prefersReducedMotion.current ||
            !document.startViewTransition ||
            noTransitions
        ) {
            flow = next
            return
        }

        pending = next
        // The view transition moves the screen to its new place; the screen's
        // own glide (Sync.svelte) would move it a second time underneath.
        const root = document.documentElement
        root.classList.add("switching")
        const transition = document.startViewTransition(async () => {
            flow = pending ?? next
            pending = null
            await tick()
        })
        latest = transition
        // A later transition skips this one, and keeps the class until it
        // ends itself.
        transition.finished.finally(() => {
            if (latest === transition) root.classList.remove("switching")
        })
    }

    /// The last view transition started.
    let latest: ViewTransition | null = null

    /// The newest flow while a view transition waits to draw it.
    let pending: Flow | null = null

    /// What had keyboard focus before the screen last changed.
    let focused: Element | null = null

    /// The screen's name, and the one before this flow.
    const named = $derived(view.screen)
    let before: string | null = null

    /// The stage holds the focus because the screen had no main button to
    /// give it to yet, such as a greyed Continue.
    let parked = false

    $effect.pre(() => {
        void view
        focused = document.activeElement
    })

    // A button that goes with its screen — Import, Stop, Continue — takes
    // the focus with it, and Tab would start again from the top. The focus
    // moves to the new screen's main button instead, or to the screen itself
    // when it has none. Focus that is elsewhere is left where it is.
    $effect(() => {
        void view
        const changed = named !== before
        before = named
        if (!focused) return
        // A click on the stage's empty space focuses the stage; that is not
        // lost focus unless the screen around it changed, or the stage was
        // only holding it until the main button could take it.
        const onStage = focused.hasAttribute("data-stage")
        const lost = !focused.isConnected || (onStage && (changed || parked))
        if (!lost) {
            // Moved by the person: a later click on the stage is theirs.
            if (!onStage) parked = false
            return
        }

        const stage = document.querySelector<HTMLElement>("[data-stage]")
        // A greyed button cannot take the focus. Nor does a link such as
        // Copy details, where Enter would do something else than go on.
        const main = stage?.querySelector<HTMLElement>(
            ":is(.btn-main, [data-action]):not(:disabled)",
        )
        parked = !main
        ;(main ?? stage)?.focus()
    })

    /// Parts of what the screen says, each a sentence, the empty ones left out.
    const sentences = (...parts: (string | null | undefined)[]) =>
        parts
            .filter(Boolean)
            .map((part) => (/[.!?…]$/.test(part!) ? part : `${part}.`))
            .join(" ")

    /// What a screen reader is told, at the moments worth telling: the same
    /// words the screen shows, so the two never say different things — the
    /// warning, the reason and what to do next with them.
    const announcement = $derived.by(() => {
        switch (view.screen) {
            case "setup":
            case "prompt":
                return sentences(
                    view.said.title,
                    view.said.detail,
                    view.said.reason,
                )
            // Progress counts retries and skipped files. Only the report
            // knows how many photos were imported.
            case "importing":
                return view.percent === 100
                    ? "Finishing the import."
                    : `Import in progress, ${Math.floor(view.percent / 10) * 10}%.`
            // "312 photos and videos, 4.1 GB to import": the big number
            // alone would run into its caption.
            case "ready":
                return sentences(
                    flow.favoritesOnly ? "Only favorites" : null,
                    `${count(view.items)} ${view.items === 1 ? "photo or video" : "photos and videos"}, ${size(view.bytes)} to import`,
                    // When an update blocks Import, the footer already
                    // announces the restart on every screen.
                    view.blocked ? null : view.warning?.text,
                )
            case "done":
                return sentences(
                    view.title,
                    view.detail,
                    view.reason,
                    view.badge === "done" ? ICLOUD : null,
                    view.after,
                )
            case "current":
                return sentences(
                    flow.favoritesOnly ? "Favorites up to date" : "Up to date",
                    view.detail,
                    ICLOUD,
                )
            // Once per phase, without announcing each new count.
            case "counting":
                return SCAN[view.phase]
        }
    })

    /// Ctrl with +, − and 0 sizes the window, and F1 opens the help. On a Mac
    /// the menus hold these, and take the keys before the page sees them.
    function keys(event: KeyboardEvent) {
        if (mac) return

        if (event.key === "F1") {
            event.preventDefault()
            tell("show_help", { page: "help" })
            return
        }

        if (!event.ctrlKey) return

        const steps: Record<string, Commands["zoom"]["step"]> = {
            "=": "in",
            "+": "in",
            "-": "out",
            "0": "actual",
        }
        const step = steps[event.key]

        if (!step) return

        event.preventDefault()
        tell("zoom", { step })
    }

    // A button press counts once. The next screen's button can sit where the
    // last one was — Import where "Use this folder" was, Stop inside Import —
    // so the second click of a double-click, or a held Enter, would press it.
    // Every button here is pressed once; a field keeps its double-click.
    function once(event: MouseEvent | KeyboardEvent) {
        const again =
            event instanceof MouseEvent
                ? event.detail > 1
                : event.repeat && event.key === "Enter"
        if (again && (event.target as Element).closest?.("button")) {
            event.preventDefault()
            event.stopPropagation()
        }
    }

    // What the window listens to, for as long as it is here. Both subscriptions
    // are asked for asynchronously and can arrive after the window has gone, so
    // one keeps them and one lets them go.
    $effect(() => {
        let live = true
        const stops: (() => void)[] = []

        const keep = (asked: Promise<() => void>) =>
            asked
                .then((stop) => {
                    if (live) stops.push(stop)
                    else stop()
                })
                .catch((e) => console.error("listen", e))

        keep(
            // Only the overlay: Rust hears the drop itself and decides whether
            // what landed is a folder.
            getCurrentWebview().onDragDropEvent(({ payload: drag }) => {
                dragging = drag.type === "enter" || drag.type === "over"
            }),
        )

        let heard = false

        void keep(
            listen<Flow>("flow", (event) => {
                heard = true
                land(event.payload)
            }),
        )
            .then(() => ask<"flow", Flow>("flow"))
            .then((first) => {
                // Rust worked that answer out before it published anything that
                // landed while it was on its way here. The newer one wins.
                if (!heard) land(first)
            })
            .catch((e) => console.error("flow", e))

        return () => {
            live = false
            stops.forEach((stop) => stop())
        }
    })
</script>

<svelte:window onkeydown={keys} onclickcapture={once} onkeydowncapture={once} />

<!-- The window has one size, set in tauri.conf.json, and every screen fills
     it: a window that fits each screen jumps as the screens change. -->
<main class="flex h-screen cursor-default flex-col text-sm select-none">
    <BitsConfig defaultPortalTo="body > main">
        {#if view.screen === "setup"}
            <Setup {view} updates={flow.updates} />
        {:else if flow.folder.folder === "known"}
            <Sync {view} {flow} folder={flow.folder} />
        {/if}
    </BitsConfig>

    <p aria-live="polite" class="sr-only">{announcement}</p>

    <!-- Drag a folder anywhere onto the window and it becomes the one photos
         go to. The overlay is the only thing that says so, and it says it for
         exactly as long as the folder is over the window. -->
    {#if dragging && flow.run?.run !== "copying"}
        <div
            class="fixed inset-0 z-50 grid place-items-center bg-canvas p-6"
            transition:fade={{
                duration: prefersReducedMotion.current ? 0 : 100,
            }}
        >
            <div
                class="flex flex-col items-center gap-3 rounded-2xl border-2 border-dashed border-ink/55 px-8 py-8"
            >
                <FolderInput
                    size={36}
                    strokeWidth={1.5}
                    aria-hidden="true"
                    class="text-ink"
                />
                <p class="text-sm font-semibold">Drop a folder</p>
                <p class="text-center text-balance text-muted">
                    Rollport imports photos and videos into this folder.
                </p>
            </div>
        </div>
    {/if}
</main>
