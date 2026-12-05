<script lang="ts">
    import type { Snippet } from "svelte"
    import { tell, type Link } from "../flow"

    // Under what went wrong: a page that helps, opened in the browser, or
    // another small action in the same look.
    let props: { children: Snippet } & (
        Pick<Link, "page" | "section"> | { onclick: () => void }
    ) = $props()
</script>

<button
    type="button"
    onclick={() =>
        "page" in props
            ? tell("show_help", { page: props.page, section: props.section })
            : props.onclick()}
    class="mt-2 rounded px-1 text-xs text-muted underline decoration-faint underline-offset-2 transition-colors hover:text-ink hover:decoration-current"
>
    {@render props.children()}
</button>
