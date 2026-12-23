import { phoneCategory } from "./phone";
import { Category } from "./types";
import { videoCategory } from "./video";

const isLinux = navigator.userAgent.includes("Linux");

/** Every category on the home screen, in display order. */
export const categories: Category[] = [videoCategory, phoneCategory].filter((c) => !c.linuxOnly || isLinux);
