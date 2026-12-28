// e2e/run starts the server and sets TOPOS_URL, TOPOS_SERVER and TOPOS_CLI.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  // `e2e/run look` takes pictures, and tests nothing.
  testMatch: process.env.LOOK_DIR ? "look.ts" : "*.spec.ts",
  workers: 4,
  fullyParallel: true,
  forbidOnly: true,
  // Generous timeouts tolerate a busy host; e2e/many.ts measures performance.
  timeout: 120_000,
  expect: { timeout: 30_000 },
  reporter: "list",
  // Playwright cleans outputDir on start, so server.log lives in the parent directory.
  outputDir: "../target/e2e/playwright",
  use: {
    trace: "retain-on-failure",
    viewport: { width: 1280, height: 800 },
  },
});
