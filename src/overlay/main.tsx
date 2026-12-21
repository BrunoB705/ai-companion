import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "../index.css";
import OverlayApp from "./OverlayApp";

document.documentElement.style.backgroundColor = "transparent";
document.body.style.backgroundColor = "transparent";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <OverlayApp />
  </StrictMode>,
);
