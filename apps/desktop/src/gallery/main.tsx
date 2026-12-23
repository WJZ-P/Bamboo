import { createRoot } from "react-dom/client";

import { startTheme } from "../theme";
import { Gallery } from "./Gallery";

startTheme();
const root = document.getElementById("root");
if (root) createRoot(root).render(<Gallery />);
