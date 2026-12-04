import { createMaboxEnvironmentAtoms } from "@t3tools/client-runtime/state/mabox";

import { connectionAtomRuntime } from "../connection/runtime";

export const maboxEnvironment = createMaboxEnvironmentAtoms(connectionAtomRuntime);
