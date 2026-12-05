// The help pages and their sections, in order: the navigation lists them, and
// each section takes its heading from here by id. The ids are stable, so the
// app can link to them.
export const help = [
    { href: "/help", label: "Overview", sections: [] },
    {
        href: "/help/getting-started",
        label: "Get started",
        // Steps for one system only carry it: the sidebar shows them for that
        // system, as the page does.
        sections: [
            {
                id: "apple-devices",
                title: "Install Apple Devices",
                os: "windows",
            },
            { id: "usbmuxd", title: "Install usbmuxd", os: "linux" },
            { id: "install", title: "Download and install" },
            { id: "connect", title: "Connect your iPhone" },
            { id: "folder", title: "Choose a folder" },
            { id: "import", title: "Import" },
        ],
    },
    {
        href: "/help/using",
        label: "Using Rollport",
        sections: [
            { id: "options", title: "Choose what to import" },
            { id: "file-names", title: "How files are named" },
            { id: "copying", title: "During an import" },
            { id: "again", title: "After an import, and the next one" },
            { id: "folders", title: "Folders and iPhones" },
            { id: "keys", title: "Keyboard shortcuts" },
            { id: "updates", title: "Updating Rollport" },
            { id: "remembered", title: "What Rollport remembers" },
        ],
    },
    {
        href: "/help/troubleshooting",
        label: "Troubleshooting",
        // The page is itself a list of these questions: the sidebar would
        // only repeat it.
        listed: false,
        sections: [
            {
                id: "mac-cannot-open",
                title: "The Mac will not open Rollport",
            },
            {
                id: "windows-protected",
                title: "Windows says it protected your PC",
            },
            {
                id: "windows-apple-devices",
                title: "Windows does not find the iPhone",
            },
            { id: "linux-usbmuxd", title: "Linux does not find the iPhone" },
            {
                id: "nothing-happens",
                title: "Nothing happens when I connect the iPhone",
            },
            { id: "trust-refused", title: "Trust was refused" },
            {
                id: "cannot-connect",
                title: "Cannot connect to the iPhone",
            },
            {
                id: "camera-roll",
                title: "Cannot read the camera roll",
            },
            {
                id: "photos-unread",
                title: "Cannot tell which photos are hidden",
            },
            { id: "folder-unusable", title: "Cannot use this folder" },
            { id: "not-enough-space", title: "Not enough space" },
            {
                id: "not-copied",
                title: "Some files could not be copied",
            },
            {
                id: "counts",
                title: "The numbers differ from the iPhone",
            },
            { id: "icloud", title: "Photos kept in iCloud are missing" },
            {
                id: "folder-busy",
                title: "Another import is running",
            },
            { id: "network-drive", title: "The folder is on a network drive" },
            { id: "linux-blank", title: "The window is empty on Linux" },
            {
                id: "windows-heic",
                title: "Windows cannot open the photos or videos",
            },
            { id: "update-failed", title: "The update does not work" },
            { id: "forget", title: "Make Rollport forget its folders" },
            { id: "something-else", title: "Something else" },
        ],
    },
] as const satisfies readonly {
    href: string
    label: string
    /** The sidebar lists the sections of the open page, unless false. */
    listed?: false
    sections: readonly {
        id: string
        title: string
        os?: "windows" | "linux"
    }[]
}[]

export type SectionId = (typeof help)[number]["sections"][number]["id"]

/** The questions on Troubleshooting, which the app links to by id. */
export type Question = Extract<
    (typeof help)[number],
    { href: "/help/troubleshooting" }
>["sections"][number]["id"]

export function sectionTitle(id: SectionId): string {
    for (const page of help)
        for (const section of page.sections)
            if (section.id === id) return section.title
    throw new Error(`no help section ${id}`)
}
