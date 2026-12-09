import { mount } from "svelte";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./app.css";
import App from "./App.svelte";
import Picker from "./Picker.svelte";

/** The quick-picker window loads the same page; `?picker` shows it in the browser mock. */
function isPicker() {
  if (new URLSearchParams(location.search).has("picker")) return true;
  try {
    return getCurrentWindow().label === "picker";
  } catch {
    return false;
  }
}

const app = mount(isPicker() ? Picker : App, { target: document.getElementById("app")! });

export default app;
