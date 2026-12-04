<script lang="ts">
    import type { Snippet } from "svelte"
    import { DropdownMenu } from "bits-ui"
    import { getVersion } from "@tauri-apps/api/app"
    import CircleHelp from "@lucide/svelte/icons/circle-help"
    import Download from "@lucide/svelte/icons/download"
    import LoaderCircle from "@lucide/svelte/icons/loader-circle"
    import RefreshCw from "@lucide/svelte/icons/refresh-cw"
    import RotateCw from "@lucide/svelte/icons/rotate-cw"
    import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right"
    import Settings from "@lucide/svelte/icons/settings"
    import TriangleAlert from "@lucide/svelte/icons/triangle-alert"
    import X from "@lucide/svelte/icons/x"
    import { size, tell, type Updates } from "../flow"

    // The row at the bottom of every screen, with a menu at its end: the
    // help, the update check, and a newer Rollport when one is out.
    let props: {
        /// `newer` is null while a copy runs: installing would end it.
        updates: Updates
    } & (
        | {
              /// A bar: what the run is doing, or the way into Options.
              variant: "status"
              children: Snippet
          }
        | {
              /// Only the menu, in the corner where the status bar has it; no
              /// bar, since there is nothing else to hold.
              variant: "help"
          }
    ) = $props()

    let version = $state("")
    getVersion()
        .then((answer) => (version = answer))
        .catch(() => {})

    const newer = $derived(props.updates.newer)
    // What a click on the update does, or why the last try failed.
    const sub = $derived(
        newer?.stage === "downloading"
            ? newer.total
                ? `${size(newer.got)} of ${size(newer.total)}`
                : `${size(newer.got)} so far`
            : newer?.stage === "installing"
              ? "Installing, then restarting"
              : newer?.stage === "retry"
                ? newer.reason
                : newer?.stage === "download"
                  ? (newer.reason ?? "On the website")
                  : "Restarts to update",
    )
    const failed = $derived(
        newer?.stage === "retry" ||
            (newer?.stage === "download" && !!newer.reason),
    )
    const short = $derived(
        newer?.stage === "download"
            ? "Download"
            : newer?.stage === "downloading"
              ? "Cancel"
              : newer?.stage === "installing"
                ? "Updating"
                : newer?.stage === "retry"
                  ? "Try again"
                  : "Update",
    )
    const act = () =>
        newer?.stage === "download"
            ? tell("show_help", { page: "download" })
            : newer?.stage === "downloading"
              ? tell("cancel_update")
              : tell("install_update")
    const item =
        "flex min-h-9 cursor-default items-center gap-2.5 rounded-md px-2 py-2 outline-none select-none data-disabled:text-muted data-highlighted:bg-element"
</script>

<footer
    class="flex h-12 shrink-0 items-center pr-3 {props.variant === 'status'
        ? 'justify-between gap-2 border-t border-line bg-subtle pl-4 text-xs text-muted'
        : 'justify-end'}"
>
    {#if props.variant === "status"}
        {@render props.children()}
    {/if}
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
                        props.variant === "status"
                            ? "ring-subtle"
                            : "ring-canvas",
                    ]}
                ></span>
            {/if}
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
            <DropdownMenu.Content
                align="end"
                sideOffset={4}
                collisionPadding={8}
                class="z-60 w-80 rounded-lg border border-line bg-canvas p-1 text-sm shadow-lg transition-[opacity,translate] duration-150 ease-out outline-none data-ending-style:translate-y-2 data-ending-style:opacity-0 data-starting-style:translate-y-2 data-starting-style:opacity-0 motion-reduce:transition-none"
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
                                "flex h-4.5 w-8 shrink-0 items-center rounded-full p-0.5 transition-colors",
                                checked ? "bg-ink" : "bg-edge",
                            ]}
                        >
                            <span
                                class={[
                                    "size-3.5 rounded-full bg-canvas shadow-xs transition-transform motion-reduce:transition-none",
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
                {#if newer}
                    <DropdownMenu.Separator class="-mx-1 my-1 h-px bg-line" />
                    <DropdownMenu.Item
                        class="flex cursor-default items-center gap-3 rounded-md px-2 py-2 outline-none select-none data-highlighted:bg-element"
                        disabled={newer.stage === "installing"}
                        onSelect={act}
                    >
                        <span class="min-w-0 grow">
                            <span class="block font-medium text-ink">
                                Rollport {newer.version}
                            </span>
                            <span
                                class={[
                                    "flex w-fit items-center gap-1 text-xs",
                                    // A failure reads as a small alert.
                                    failed
                                        ? "mt-0.5 rounded-sm bg-tomato-3 px-1.5 py-0.5 text-tomato-11"
                                        : "text-muted",
                                ]}
                            >
                                <!-- The mark every failure in the app carries. -->
                                {#if failed}
                                    <TriangleAlert
                                        size={12}
                                        strokeWidth={2.5}
                                        aria-hidden="true"
                                        class="shrink-0"
                                    />
                                {/if}
                                {sub}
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
                            {#if newer.stage === "installing"}
                                <LoaderCircle
                                    size={13}
                                    aria-hidden="true"
                                    class="animate-spin motion-reduce:animate-none"
                                />
                            {:else if newer.stage === "download"}
                                <ArrowUpRight size={13} aria-hidden="true" />
                            {:else if newer.stage === "downloading"}
                                <X size={13} aria-hidden="true" />
                            {:else if newer.stage === "retry"}
                                <RotateCw size={13} aria-hidden="true" />
                            {:else}
                                <Download size={13} aria-hidden="true" />
                            {/if}
                            {short}
                        </span>
                    </DropdownMenu.Item>
                {/if}
            </DropdownMenu.Content>
        </DropdownMenu.Portal>
    </DropdownMenu.Root>
</footer>
