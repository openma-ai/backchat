import {defineConfig} from 'vitest/config';
export default defineConfig({test:{environment:'node',include:['native/scripts/capture-event-enricher.test.ts']}});
