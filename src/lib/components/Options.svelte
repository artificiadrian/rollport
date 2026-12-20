<script lang="ts">
    import { tick } from "svelte"
    import Check from "@lucide/svelte/icons/check"
    import ChevronDown from "@lucide/svelte/icons/chevron-down"
    import EyeOff from "@lucide/svelte/icons/eye-off"
    import Lock from "@lucide/svelte/icons/lock"
    import Menu from "./Menu.svelte"
    import { ICONS } from "../icons"
    import {
        EVERYTHING,
        KINDS,
        LAYOUTS,
        count,
        ask,
        capital,
        keyOf,
        named,
        tell,
        when,
        type Flow,
        type Folder,
        type Range,
        type Roll,
    } from "../flow"

    // The date range belongs to the run and Only favorites to the session.
    // The folder keeps media types and file names in its rollport-library.db.
    let {
        folder,
        range,
        favoritesOnly,
        presets,
        roll,
    }: {
        folder: Extract<Folder, { folder: "known" }>
        range: Range
        favoritesOnly: boolean
        presets: Flow["presets"]
        /// The iPhone's camera roll once it is read: how many new files each
        /// date range and each kind would bring.
        roll: Extract<Roll, { roll: "done" }> | null
    } = $props()

    const onrange = (range: Range) => tell("set_range", { range })
    // A previous scan may have let us choose Favorites. Always allow
    // turning the filter off, even if the latest scan cannot read it.
    const unavailable = $derived(
        roll?.favoritesAvailable === false && !favoritesOnly,
    )
    const favoritesHint = $derived(
        unavailable
            ? "Unavailable on this scan"
            : "This filter stays on across iPhones and folders until you turn it off or quit Rollport.",
    )

    /// Rust answers a refused pattern with why, in words to show as they are.
    async function onlayout(layout: string) {
        try {
            await ask("set_layout", { layout })
        } catch (reason) {
            trouble = String(reason)
        }
    }

    const id = $props.id()

    const from = $derived(range.range === "between" ? range.from : daysAgo(6))
    const to = $derived(range.range === "between" ? range.to : daysAgo(0))

    function pickDate(value: string) {
        if (value === "between") {
            onrange({ range: "between", from, to })
            return
        }

        const preset = presets.find((preset) => keyOf(preset.range) === value)

        if (preset) onrange(preset.range)
    }

    // Either date on its own is half an answer, so the other one comes along.
    function edge(which: "from" | "to", value: string) {
        if (!value) return

        onrange({
            range: "between",
            from: which === "from" ? value : from,
            to: which === "to" ? value : to,
        })
    }

    /// A day this many days back, as the calendar here reads it. toISOString()
    /// is UTC, which east of Greenwich hands back yesterday all evening.
    function daysAgo(days: number) {
        const now = new Date()
        const day = new Date(
            now.getFullYear(),
            now.getMonth(),
            now.getDate() - days,
        )

        return [
            day.getFullYear(),
            String(day.getMonth() + 1).padStart(2, "0"),
            String(day.getDate()).padStart(2, "0"),
        ].join("-")
    }

    /// The one value no layout can have — a layout has to print {name} — so the
    /// menu can carry an answer that is not a layout yet.
    const OWN = "own"

    let field = $state<HTMLInputElement>()

    /// Choosing "a pattern of your own" is a decision in itself, and can be
    /// made while a preset is still in force. Until a pattern is typed, that
    /// preset is what names files and Rust is not told otherwise.
    let asked = $state(false)

    /// Why the pattern in the field is not one this folder can keep, if it is
    /// not. Empty is the ordinary case.
    let trouble = $state("")
    let takesTrouble = $state("")

    /// The field holds a pattern not yet sent, so the folder's example is of
    /// the one before it.
    let editing = $state(false)

    /// The named layout the folder uses, if it is one of ours.
    const preset = $derived(
        LAYOUTS.find((option) => option.layout === folder.layout),
    )

    const own = $derived(asked || !preset)

    async function pickLayout(value: string) {
        trouble = ""

        if (value !== OWN) {
            asked = false
            onlayout(value)
            return
        }

        asked = true
        // The field is only drawn once the answer is "own".
        await tick()
        field?.focus()
        field?.select()
    }

    function commit(next: string) {
        const pattern = next.trim()
        editing = false

        // Nothing typed: the preset still in force is the answer.
        if (!pattern) {
            trouble = ""
            asked = false
            return
        }

        // A refused pattern stays in the field, where the correction is made.
        onlayout(pattern)
    }

    const row = "relative flex h-10 items-center gap-3 px-4"
    // The ring sits inside the row: the panel scrolls, and clips anything
    // drawn outside it. Important, to win over the ring in design.css, which
    // is outside Tailwind's layers.
    const trigger = `${row} w-full text-left transition-colors -outline-offset-2! hover:bg-subtle focus-visible:bg-subtle data-[state=open]:bg-subtle`

    // Each range with how many new photos and videos it would bring. Two
    // dates of your own are only counted once they are the range.
    const dates = $derived([
        ...presets.map((preset) => ({
            value: keyOf(preset.range),
            label: when(preset.range),
            aside:
                preset.items === null
                    ? undefined
                    : `${count(preset.items)} new`,
        })),
        {
            value: "between",
            label: "Between two dates",
            aside:
                roll && range.range === "between"
                    ? `${count(roll.new.items)} new`
                    : undefined,
        },
    ])

    // Each kind is ticked on its own, with how many new files of it the
    // iPhone holds. The last one ticked cannot be unticked: an import of
    // nothing is not an answer, and Rust refuses it too. Below them, the
    // Hidden album, which is photos and videos of any kind.
    const kinds = $derived([
        ...KINDS.map(({ kind, noun }) => ({
            value: kind,
            // A Live Photo's videos are part of it: ticked under it, and only
            // while it is.
            label: kind === "liveVideos" ? "With their videos" : capital(noun),
            icon: ICONS[kind],
            aside: roll ? `${count(roll.counts[kind])} new` : undefined,
            indent: kind === "liveVideos",
            disabled:
                kind === "liveVideos" && !folder.takes.includes("livePhotos"),
        })),
        {
            value: "hidden",
            label: "Hidden album",
            icon: EyeOff,
            aside: roll ? `${count(roll.hidden)} new` : undefined,
            indent: false,
            disabled: false,
        },
    ])

    // Rust refuses a list that takes nothing, and the menu shows its answer.
    async function tickKinds(values: string[]) {
        takesTrouble = ""
        try {
            await ask("set_takes", {
                takes: [...EVERYTHING, "hidden" as const].filter((name) =>
                    values.includes(name),
                ),
            })
        } catch (reason) {
            takesTrouble = String(reason)
        }
    }

    const NAMES = [
        ...LAYOUTS.map((option) => ({
            value: option.layout,
            label: option.name,
            detail: option.example,
            mono: true,
        })),
        {
            value: OWN,
            label: "A pattern of your own",
            detail: "You write it, such as {taken:%Y}/{name}",
        },
    ]

    const input =
        "h-7 min-w-0 cursor-text rounded-md border border-muted bg-subtle px-2 select-text transition-colors hover:border-ink"
</script>

{#snippet answer(value: string, mono = false)}
    <span class="ml-auto flex min-w-0 items-center gap-2 font-medium">
        <span class="truncate {mono ? 'font-mono text-xs' : ''}">{value}</span>
        <ChevronDown size={12} class="shrink-0 text-muted" aria-hidden="true" />
    </span>
{/snippet}

<!-- Why a choice was not saved, under the row it belongs to. -->
{#snippet refused(reason: string)}
    <p class="px-4 pb-3 text-xs text-pretty text-tomato-11" role="alert">
        {reason}
    </p>
{/snippet}

<div class="divide-y divide-line">
    <!-- A row and the fields it opens are one group: no line between them. -->
    <div>
        <Menu
            value={keyOf(range)}
            items={dates}
            onchoose={pickDate}
            label="Date taken, not saved with the folder"
            title="Not saved with the folder. Rollport goes back to Any date the next time it opens."
            class={trigger}
        >
            <span class="shrink-0 text-muted" aria-hidden="true">
                Date taken
            </span>
            <!-- "Between two dates" is how you ask for two dates; it is not what
                 the answer says once you have. -->
            {@render answer(when(range))}
        </Menu>

        {#if range.range === "between"}
            <div class="flex items-center gap-2 px-4 pb-3 text-xs tabular-nums">
                <input
                    type="date"
                    value={from}
                    max={to}
                    aria-label="First day"
                    onchange={(event) =>
                        edge("from", event.currentTarget.value)}
                    class="{input} flex-1"
                />
                <span class="shrink-0 text-muted">to</span>
                <input
                    type="date"
                    value={to}
                    min={from}
                    aria-label="Last day"
                    onchange={(event) => edge("to", event.currentTarget.value)}
                    class="{input} flex-1"
                />
            </div>
        {/if}
    </div>

    <div>
        <Menu
            ticked={folder.takes}
            ontick={tickKinds}
            items={kinds}
            label="Media types, saved with this folder"
            title="Saved with this folder."
            class={trigger}
        >
            <span class="shrink-0 text-muted" aria-hidden="true">
                Media types
            </span>
            {@render answer(named(folder.takes))}
        </Menu>
        {#if takesTrouble}
            {@render refused(takesTrouble)}
        {/if}
    </div>

    <button
        type="button"
        role="checkbox"
        aria-checked={favoritesOnly}
        aria-labelledby="{id}-favorites-label"
        aria-describedby="{id}-favorites"
        title={favoritesHint}
        disabled={unavailable}
        class={trigger}
        onclick={() => tell("set_favorites_only", { enabled: !favoritesOnly })}
    >
        <span id="{id}-favorites-label" class="mr-auto text-muted">
            Only favorites
        </span>
        {#if favoritesOnly}
            <span class="text-xs text-muted" aria-hidden="true">
                This session
            </span>
        {/if}
        <span
            id="{id}-favorites"
            class={unavailable ? "text-xs text-muted" : "sr-only"}
        >
            {favoritesHint}
        </span>
        <span
            aria-hidden="true"
            class="flex size-4 items-center justify-center rounded-sm border {favoritesOnly
                ? 'border-ink bg-ink text-canvas'
                : 'border-muted'}"
        >
            {#if favoritesOnly}
                <Check size={12} strokeWidth={3} />
            {/if}
        </span>
    </button>

    <!-- The naming stopped being a question when the folder named its first
         file. It is a thing that happened, not a control that was turned off. -->
    {#if folder.frozen}
        <div
            class={row}
            title="The first import set this, so every file in this folder is named the same way."
        >
            <span class="shrink-0 text-muted">File names</span>
            <span class="ml-auto flex min-w-0 items-center gap-2">
                <!-- A pattern of its own has no name, so it shows itself. -->
                {#if preset}
                    <span class="truncate font-medium">{preset.name}</span>
                {:else}
                    <span class="truncate font-mono text-xs select-text">
                        {folder.layout}
                    </span>
                {/if}
                <Lock
                    size={12}
                    class="shrink-0 text-muted"
                    aria-hidden="true"
                />
                <span class="sr-only">
                    , locked: the first import set this, so every file in this
                    folder is named the same way
                </span>
            </span>
        </div>
    {:else}
        <div>
            <Menu
                value={own ? OWN : folder.layout}
                items={NAMES}
                onchoose={pickLayout}
                label="File names, saved with this folder"
                title="Saved with this folder. The first import sets it for good."
                class={trigger}
            >
                <span class="shrink-0 text-muted" aria-hidden="true">
                    File names
                </span>
                {@render answer(
                    own ? "A pattern of your own" : (preset?.name ?? ""),
                )}
            </Menu>

            {#if own}
                <!-- The field is positioned, so its focus ring paints over the
                     highlighted row above it, which is positioned too. -->
                <div class="px-4 pb-3">
                    <input
                        bind:this={field}
                        type="text"
                        spellcheck="false"
                        autocapitalize="off"
                        autocorrect="off"
                        value={folder.layout}
                        aria-label="Naming pattern"
                        aria-invalid={trouble ? "true" : undefined}
                        aria-describedby={trouble || editing
                            ? `${id}-help`
                            : `${id}-example ${id}-help`}
                        oninput={() => {
                            trouble = ""
                            editing = true
                        }}
                        onchange={(event) => commit(event.currentTarget.value)}
                        class="{input} relative w-full font-mono text-xs"
                    />
                    <!-- Rust names the example, as it will name the files. -->
                    {#if !trouble && !editing}
                        <p id="{id}-example" class="mt-2 text-xs break-all">
                            <span class="text-muted">For example</span>
                            <span class="font-mono select-text">
                                {folder.example}
                            </span>
                        </p>
                    {/if}
                    <p
                        id="{id}-help"
                        class="mt-2 text-xs text-pretty {trouble
                            ? 'text-tomato-11'
                            : 'text-muted'}"
                    >
                        {#if trouble}
                            <span role="alert">
                                <!-- Its tokens set as code, as in the hint. -->
                                {#each trouble.split(/(\{[^}]*\})/) as part, index (index)}
                                    {#if part.startsWith("{")}
                                        <span
                                            class="font-mono whitespace-nowrap"
                                        >
                                            {part}
                                        </span>
                                    {:else}
                                        {part}
                                    {/if}
                                {/each}
                            </span>
                        {:else}
                            <!-- A token never breaks at its hyphens. -->
                            <span class="font-mono whitespace-nowrap">
                                {"{name}"}
                            </span>
                            is the iPhone’s name for the file,
                            <span class="font-mono whitespace-nowrap">
                                {"{taken:%Y-%m-%d}"}
                            </span>
                            is the date it was taken, and
                            <span class="font-mono">/</span> makes a folder.
                        {/if}
                    </p>
                </div>
            {:else if trouble}
                {@render refused(trouble)}
            {/if}
        </div>
    {/if}
</div>
