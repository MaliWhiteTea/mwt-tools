import { createElement } from "react";
import { VideoIcon } from "../../components/Icons";
import { Category } from "../types";
import { VideoTool } from "./VideoTool";

export const videoCategory: Category = {
  id: "video",
  title: "Video",
  description: "Kırp, hızlandır, yavaşlat, sesini kapat ve yeni dosya olarak kaydet.",
  icon: createElement(VideoIcon),
  component: VideoTool,
};
