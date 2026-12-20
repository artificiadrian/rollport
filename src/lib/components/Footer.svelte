<script lang="ts">
    import type { Snippet } from "svelte"
    import { DropdownMenu } from "bits-ui"
    import CircleHelp from "@lucide/svelte/icons/circle-help"
    import Download from "@lucide/svelte/icons/download"
    import LoaderCircle from "@lucide/svelte/icons/loader-circle"
    import RefreshCw from "@lucide/svelte/icons/refresh-cw"
    import RotateCw from "@lucide/svelte/icons/rotate-cw"
    import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right"
    import Settings from "@lucide/svelte/icons/settings"
    import TriangleAlert from "@lucide/svelte/icons/triangle-alert"
    import X from "@lucide/svelte/icons/x"
    import { offer, tell, type Newer, type Updates } from "../flow"

    // The row at the bottom of every screen, with a menu at its end: the
    // help, the update check, and a newer Rollport when one is out.
    let props: {
        updates: Updates
        /// A bar: what the run is doing, or the way into Options. Without
        /// it, only the menu, in the corner where the bar has it.
        children?: Snippet
    } = $props()

    // Set by Rust in the script it injects, so the menu needs no answer.
    const version =
        (window as { __ROLLPORT_VERSION__?: string }).__ROLLPORT_VERSION__ ?? ""

    const newer = $derived(props.updates.newer)
    const shown = $derived(newer && offer(newer))
    const ICONS: Record<Newer["stage"], typeof Download> = {
        offered: Download,
        downloading: X,
        installing: LoaderCircle,
        retry: RotateCw,
        manual: ArrowUpRight,
    }
    const act = () => {
        if (shown?.act === "install") tell("install_update")
        else if (shown?.act === "cancel") tell("cancel_update")
        else if (shown?.act === "website")
            tell("show_help", { page: "download" })
    }
    const item =
        "flex min-h-9 cursor-default items-center gap-2.5 rounded-md px-2 py-2 outline-none select-none data-disabled:text-muted data-highlighted:bg-element"
</script>

<footer
    class="flex h-12 shrink-0 items-center pr-3 {props.children
        ? 'justify-between gap-2 border-t border-line bg-subtle pl-4 text-xs text-muted'
        : 'justify-end'}"
>
    {@render props.children?.()}
    <DropdownMenu.Root>
        <!-- The help, the update check, and the version. A 28 px target;
             -mr-1 keeps the cog where the help circle was. A dot on it says
             a newer Rollport is out, offered at the end of the menu. -->
        <DropdownMenu.Trigger
            aria-label={newer
                ? `Help and settings, Rollport ${newer.version} is out`
                : "Help and settings"}
            title={newer
                ? `Help and settings. Rollport ${newer.version} is out.`
                : "Help and settings"}
            class="relative -mr-1 grid size-7 shrink-0 place-items-center rounded-full text-muted transition-colors hover:bg-element hover:text-ink active:bg-fill data-[state=open]:bg-element data-[state=open]:text-ink"
        >
            <Settings size={16} aria-hidden="true" />
            {#if newer}
                <!-- Pulses a few times as it appears, then stays still. -->
                <span
                    class="absolute top-1 right-1 size-2 animate-ping rounded-full bg-ink [animation-iteration-count:3] motion-reduce:hidden"
                ></span>
                <span
                    class={[
                        "absolute top-1 right-1 size-2 rounded-full bg-ink ring-2",
                        props.children ? "ring-subtle" : "ring-canvas",
                    ]}
                ></span>
            {/if}
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
            <DropdownMenu.Content
                align="end"
                sideOffset={4}
                collisionPadding={8}
                class="z-60 w-80 rounded-lg border border-line bg-canvas p-1 text-sm shadow-lg transition-[opacity,translate] duration-150 ease-out outline-none [view-transition-name:settings-menu] data-ending-style:translate-y-2 data-ending-style:opacity-0 data-starting-style:translate-y-2 data-starting-style:opacity-0 motion-reduce:transition-none"
            >
                <!-- Which Rollport this is, where a bug report can find it:
                     there is no About window on Windows or Linux. -->
                <div class="px-2 py-2 text-xs text-muted select-text">
                    Rollport {version}
                </div>
                <DropdownMenu.CheckboxItem
                    class={item}
                    checked={props.updates.check}
                    onCheckedChange={(check) =>
                        tell("set_update_check", { check })}
                    closeOnSelect={false}
                >
                    {#snippet children({ checked })}
                        <RefreshCw
                            size={16}
                            aria-hidden="true"
                            class="shrink-0 text-muted"
                        />
                        <span class="grow">
                            Check for updates automatically
                        </span>
                        <!-- A switch: a setting that stays, not a choice. -->
                        <span
                            class={[
                                "flex h-4.5 w-8 shrink-0 items-center rounded-full p-0.5 transition-colors forced-colors:outline",
                                checked ? "bg-ink" : "bg-muted",
                            ]}
                        >
                            <span
                                class={[
                                    "size-3.5 rounded-full bg-canvas shadow-xs transition-transform motion-reduce:transition-none forced-colors:border-7",
                                    checked && "translate-x-3.5",
                                ]}
                            ></span>
                        </span>
                    {/snippet}
                </DropdownMenu.CheckboxItem>
                <DropdownMenu.Item
                    class={item}
                    onSelect={() => tell("show_help", { page: "help" })}
                >
                    <CircleHelp
                        size={16}
                        aria-hidden="true"
                        class="shrink-0 text-muted"
                    />
                    <span class="grow">Help</span>
                    <ArrowUpRight
                        size={14}
                        aria-hidden="true"
                        class="shrink-0 text-faint"
                    />
                </DropdownMenu.Item>
                {#if newer && shown}
                    {@const Icon = ICONS[newer.stage]}
                    <DropdownMenu.Separator class="-mx-1 my-1 h-px bg-line" />
                    <!-- Stays open on a click: the download's progress and
                         the install show only here. -->
                    <DropdownMenu.Item
                        class="flex cursor-default items-center gap-3 rounded-md px-2 py-2 outline-none select-none data-highlighted:bg-element"
                        disabled={shown.act === null}
                        onSelect={act}
                        closeOnSelect={false}
                    >
                        <span class="min-w-0 grow">
                            <span class="block font-medium text-ink">
                                Rollport {newer.version}
                            </span>
                            <span
                                class={[
                                    "flex w-fit items-center gap-1 text-xs",
                                    // A failure reads as a small alert.
                                    shown.failed
                                        ? "mt-0.5 rounded-sm bg-tomato-3 px-1.5 py-0.5 text-tomato-12"
                                        : "text-muted",
                                ]}
                            >
                                <!-- The mark every failure in the app carries. -->
                                {#if shown.failed}
                                    <TriangleAlert
                                        size={12}
                                        strokeWidth={2.5}
                                        aria-hidden="true"
                                        class="shrink-0"
                                    />
                                {/if}
                                {shown.sub}
                            </span>
                            {#if newer.stage === "downloading" && newer.total}
                                <span
                                    class="mt-1.5 block h-1 overflow-hidden rounded-full bg-line"
                                >
                                    <span
                                        class="block h-full rounded-full bg-ink transition-[width] motion-reduce:transition-none"
                                        style:width="{(newer.got /
                                            newer.total) *
                                            100}%"
                                    ></span>
                                </span>
                            {/if}
                        </span>
                        <span
                            class={[
                                "flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium",
                                // Cancel is not the way on, so it is not ink.
                                newer.stage === "downloading"
                                    ? "border border-line text-ink"
                                    : "bg-ink text-canvas",
                            ]}
                        >
                            <Icon
                                size={13}
                                aria-hidden="true"
                                class={newer.stage === "installing"
                                    ? "animate-spin motion-reduce:animate-none"
                                    : undefined}
                            />
                            {shown.label}
                        </span>
                    </DropdownMenu.Item>
                {/if}
            </DropdownMenu.Content>
        </DropdownMenu.Portal>
    </DropdownMenu.Root>
    <!-- Announce a change of stage even when the menu is closed. Byte
         counts change too often for a live region. -->
    <span role="status" class="sr-only">
        {#if newer && shown}
            {#if newer.stage === "downloading"}
                Downloading Rollport {newer.version}.
            {:else if shown.failed || newer.stage === "installing"}
                Rollport {newer.version}. {shown.sub}.
            {/if}
        {/if}
    </span>
</footer>
