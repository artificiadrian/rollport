<script lang="ts">
    import type { Snippet } from "svelte"
    import { getVersion } from "@tauri-apps/api/app"
    import { tell } from "$lib/flow"

    // The row at the bottom of every screen, with the help at its end, and
    // before it the restart into a downloaded update.
    let props: {
        /// A newer Rollport that waits for a restart. Null while a copy
        /// runs: the restart would end it.
        update: string | null
    } & (
        | {
              /// A bar: what the run is doing, or the way into Options.
              variant: "status"
              children: Snippet
          }
        | {
              /// Only the help, in the corner where the status bar has it; no
              /// bar, since there is nothing else to hold.
              variant: "help"
          }
    ) = $props()

    // The version, where a bug report can find it: there is no About window
    // on Windows or Linux.
    let version = $state("")
    getVersion()
        .then((answer) => (version = answer))
        .catch(() => {})
</script>

<footer
    class="flex h-12 shrink-0 items-center pr-3 {props.variant === 'status'
        ? 'justify-between gap-2 border-t border-line bg-subtle pl-4 text-xs text-muted'
        : 'justify-end'}"
>
    {#if props.variant === "status"}
        {@render props.children()}
    {/if}
    {#if props.update}
        <button
            type="button"
            onclick={() => tell("install_update")}
            title="Rollport {props.update} is downloaded"
            class="h-6 shrink-0 rounded-full bg-element px-2.5 text-xs font-medium text-ink transition-colors hover:bg-fill active:bg-edge"
        >
            Restart to update
        </button>
    {/if}
    <!-- The help pages, opened in the browser. A 28 px target around the
         20 px circle; -mr-1 keeps the circle where it was. -->
    <button
        type="button"
        onclick={() => tell("show_help", { page: "help" })}
        aria-label="Help"
        title={version ? `Help (Rollport ${version})` : "Help"}
        class="group -mr-1 grid size-7 shrink-0 place-items-center rounded-full"
    >
        <span
            class="grid size-5 place-items-center rounded-full bg-element font-semibold text-muted transition-colors group-hover:bg-fill group-hover:text-ink group-active:bg-edge"
        >
            ?
        </span>
    </button>
</footer>
