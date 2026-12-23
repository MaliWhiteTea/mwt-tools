import { createElement } from "react";
import { PhoneIcon } from "../../components/Icons";
import { Category } from "../types";
import { PhoneTool } from "./PhoneTool";

export const phoneCategory: Category = {
  id: "phone",
  title: "Telefon",
  description: "Android telefonla bilgisayar arasında kabloyla ya da kablosuz dosya kopyala.",
  icon: createElement(PhoneIcon),
  component: PhoneTool,
  platforms: ["linux", "windows"],
};
