// Pieces of the site Blume does not draw on its own. See components/.
import { defineComponents } from "blume";

export default defineComponents({
  layout: {
    PageFooter: "./components/MermaidFences.astro",
  },
});
