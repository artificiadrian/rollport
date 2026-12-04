<script lang="ts">
    import type { Snippet } from "svelte"
    import { DropdownMenu } from "bits-ui"
    import { getVersion } from "@tauri-apps/api/app"
    import CircleHelp from "@lucide/svelte/icons/circle-help"
    import RefreshCw from "@lucide/svelte/icons/refresh-cw"
    import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right"
    import Settings from "@lucide/svelte/icons/settings"
    import { tell, type Updates } from "../flow"

    // The row at the bottom of every screen: a newer Rollport, if one is out,
    // and at the end a menu with the help and the look for updates.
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
    const item =
        "flex min-h-9 cursor-default items-center gap-2.5 rounded-md px-2 py-2 outline-none select-none data-highlighted:bg-element"
</script>

<footer
    class="flex h-12 shrink-0 items-center pr-3 {props.variant === 'status'
        ? 'justify-between gap-2 border-t border-line bg-subtle pl-4 text-xs text-muted'
        : 'justify-end'}"
>
    {#if props.variant === "status"}
        {@render props.children()}
    {/if}
    {#if newer}
        <button
            type="button"
            disabled={newer.stage === "installing"}
            onclick={() =>
                newer.stage === "download"
                    ? tell("show_help", { page: "download" })
                    : tell("install_update")}
            title={newer.stage === "download"
                ? `Rollport ${newer.version} is out. This copy does not update itself: get it from the download page.`
                : `Download and install Rollport ${newer.version}, then restart`}
            class="h-6 shrink-0 rounded-full bg-element px-2.5 text-xs font-medium text-ink transition-colors hover:bg-fill active:bg-edge disabled:text-muted disabled:hover:bg-element"
        >
            {#if newer.stage === "installing"}
                Updating…
            {:else if newer.stage === "download"}
                Download {newer.version}
            {:else}
                Update to {newer.version}
            {/if}
        </button>
    {/if}
    <DropdownMenu.Root>
        <!-- The help, the update check, and the version. A 28 px target;
             -mr-1 keeps the cog where the help circle was. -->
        <DropdownMenu.Trigger
            aria-label="Help and settings"
            title="Help and settings"
            class="-mr-1 grid size-7 shrink-0 place-items-center rounded-full text-muted transition-colors hover:bg-element hover:text-ink active:bg-fill data-[state=open]:bg-element data-[state=open]:text-ink"
        >
            <Settings size={16} aria-hidden="true" />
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
                <div class="px-2 pt-1.5 pb-1 text-xs text-muted select-text">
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
            </DropdownMenu.Content>
        </DropdownMenu.Portal>
    </DropdownMenu.Root>
</footer>
