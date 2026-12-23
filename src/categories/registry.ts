import { platform } from "../platform";
import { phoneCategory } from "./phone";
import { Category } from "./types";
import { videoCategory } from "./video";

/** Every category on the home screen, in display order. */
export const categories: Category[] = [videoCategory, phoneCategory].filter((c) => !c.platforms || c.platforms.includes(platform));
