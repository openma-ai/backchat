import { createControlHubEnvironmentAtoms } from "@t3tools/client-runtime/state/controlHub";

import { connectionAtomRuntime } from "../connection/runtime";

export const controlHubEnvironment = createControlHubEnvironmentAtoms(connectionAtomRuntime);
