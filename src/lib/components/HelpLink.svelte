<script lang="ts">
    import type { Snippet } from "svelte"
    import { tell } from "../flow"

    // Under what went wrong: a page that helps, opened in the browser, or
    // another small action in the same look.
    let props: { children: Snippet } & (
        | { page: "troubleshooting" | "apple-devices" | "linux-usbmuxd" }
        | { onclick: () => void }
    ) = $props()
</script>

<button
    type="button"
    onclick={() =>
        "page" in props
            ? tell("show_help", { page: props.page })
            : props.onclick()}
    class="mt-2 rounded px-1 text-xs text-muted underline decoration-faint underline-offset-2 transition-colors hover:text-ink hover:decoration-current"
>
    {@render props.children()}
</button>
