import { createElement } from "react";
import { PhoneIcon } from "../../components/Icons";
import { Category } from "../types";
import { PhoneTool } from "./PhoneTool";

export const phoneCategory: Category = {
  id: "phone",
  title: "Telefon",
  description: "Telefona uygulama kurmadan, kabloyla ya da kablosuz dosya kopyala.",
  icon: createElement(PhoneIcon),
  component: PhoneTool,
  platforms: ["linux", "windows"],
};
