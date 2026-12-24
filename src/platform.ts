export type Platform = "linux" | "windows" | "other";

const agent = navigator.userAgent;

export const platform: Platform = agent.includes("Windows") ? "windows" : agent.includes("Linux") ? "linux" : "other";

/** A path of this computer as its owner is used to seeing it. */
export const shownPath = (path: string) => (platform === "windows" ? path.replace(/\//g, "\\") : path);
