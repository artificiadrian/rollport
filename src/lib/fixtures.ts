// The pieces of a flow that the tests and the screenshots both build from.
// The site's demo keeps its own: it runs without imports.
import {
    EVERYTHING,
    LAYOUTS,
    type Counts,
    type Device,
    type Flow,
    type Folder,
    type Kind,
    type Need,
    type Print,
} from "./flow.ts"

export const iphone: Extract<Device, { state: "ready" }> = {
    state: "ready",
    udid: "00008110-000A",
    name: "Anna’s iPhone",
    version: "26.1",
}

/// These phones listed, the first chosen.
export const listed = (chosen: Device, ...more: Device[]): Flow["source"] => ({
    source: "listed",
    devices: [chosen, ...more],
    chosen,
})

/// The iPhone, listed and waiting for this.
export const waiting = (need: Need) =>
    listed({ state: "waiting", udid: iphone.udid, need })

/// A folder that has been read, with these changes. A preset layout comes
/// with its example; a pattern of your own brings its own.
export const folder = (
    changes: Partial<Extract<Folder, { folder: "known" }>> = {},
): Extract<Folder, { folder: "known" }> => {
    const layout = changes.layout ?? "{name}"
    return {
        folder: "known",
        path: "~/Pictures/iPhone",
        frozen: false,
        lastImport: null,
        free: 500e9,
        network: false,
        layout,
        example:
            LAYOUTS.find((option) => option.layout === layout)?.example ??
            "IMG_0001.HEIC",
        takes: EVERYTHING,
        ...changes,
    }
}

export const kinds = (photos: number, videos = 0, liveVideos = 0): Counts => ({
    photos,
    livePhotos: 0,
    liveVideos,
    videos,
    screenshots: 0,
    screenRecordings: 0,
})

export const print = (
    path: string,
    kind: Kind = "photos",
    edit = false,
): Print => ({
    path,
    name: path.split("/").pop() ?? path,
    kind,
    edit,
})
