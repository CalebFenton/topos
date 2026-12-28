// e2e/run starts the server and sets TOPOS_URL, TOPOS_TOKEN (Ann), and TOPOS_AGENT_TOKEN.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  // The tests share one workspace.
  workers: 1,
  forbidOnly: true,
  // Generous timeouts tolerate a busy host; e2e/many.ts measures performance.
  timeout: 120_000,
  expect: { timeout: 30_000 },
  reporter: "list",
  // Playwright cleans outputDir on start, so server.log lives in the parent directory.
  outputDir: "../target/e2e/playwright",
  use: {
    baseURL: process.env.TOPOS_URL,
    trace: "retain-on-failure",
    viewport: { width: 1280, height: 800 },
  },
});
