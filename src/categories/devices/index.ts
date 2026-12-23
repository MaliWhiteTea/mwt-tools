import { createElement } from "react";
import { DevicesIcon } from "../../components/Icons";
import { Category } from "../types";
import { DevicesTool } from "./DevicesTool";

export const devicesCategory: Category = {
  id: "devices",
  title: "Cihazlarım",
  description: "Telefonunla bir kez eşle, sonra her yerden dosya gönder ve dosyalarına göz at.",
  icon: createElement(DevicesIcon),
  component: DevicesTool,
  platforms: ["linux", "windows"],
};
