import { platform } from "../platform";
import { devicesCategory } from "./devices";
import { Category } from "./types";
import { videoCategory } from "./video";

/** Every category on the home screen, in display order. */
export const categories: Category[] = [videoCategory, devicesCategory].filter((c) => !c.platforms || c.platforms.includes(platform));
