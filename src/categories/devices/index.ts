import { createElement } from "react";
import { DevicesIcon } from "../../components/Icons";
import { Category } from "../types";
import { DevicesTool } from "./DevicesTool";

export const devicesCategory: Category = {
  id: "devices",
  title: "Cihazlarım",
  description: "Telefonunla dosya alıp ver: bir kez eşle, her yerden ulaş ya da kabloyu tak.",
  icon: createElement(DevicesIcon),
  component: DevicesTool,
  platforms: ["linux", "windows"],
};
