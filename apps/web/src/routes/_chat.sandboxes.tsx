import { createFileRoute } from "@tanstack/react-router";

import { MaboxSandboxesPage } from "../components/mabox/MaboxSandboxesPage";

export const Route = createFileRoute("/_chat/sandboxes")({
  component: MaboxSandboxesPage,
});
