import { ComponentType, ReactNode } from "react";
import { Platform } from "../platform";

/**
 * A tool category shown on the home screen.
 * To add a new one: create a folder under src/categories/, export a
 * Category object from it and add it to the list in registry.ts.
 */
export interface Category {
  id: string;
  title: string;
  description: string;
  icon: ReactNode;
  /** Rendered when the user opens the category. Omit to show "Yakında". */
  component?: ComponentType;
  /** Show the category only on these systems. Omit to show it everywhere. */
  platforms?: Platform[];
}
