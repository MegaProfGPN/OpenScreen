import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { UIProvider } from "@/lib/ui-config";
import App from "./App";
import "./index.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <UIProvider>
      <App />
    </UIProvider>
  </StrictMode>
);
