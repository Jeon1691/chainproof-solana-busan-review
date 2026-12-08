import {existsSync} from "node:fs";
import {defineConfig, devices} from "@playwright/test";

const address = process.env.CHAINPROOF_WEB_TEST_URL || "http://localhost:3100";
const systemChrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

export default defineConfig({
  testDir: "./tests",
  forbidOnly: Boolean(process.env.CI),
  reporter: [["list"], ["junit", {outputFile: "test-results/results.xml"}]],
  projects: [
    {name: "console", testMatch: "**/console*.spec.ts", fullyParallel: true, use: {trace: "retain-on-failure"}},
    {name: "localnet", testMatch: "**/*-local.spec.ts", workers: 1, use: {trace: "off", video: "off", screenshot: "off"}},
  ],
  use: {
    baseURL: address,
    ...devices["Desktop Chrome"],
    launchOptions: existsSync(systemChrome) ? {executablePath: systemChrome} : {},
  },
  webServer: process.env.CHAINPROOF_WEB_TEST_URL ? undefined : {
    command: "corepack pnpm dev --port 3100",
    url: address,
    reuseExistingServer: !process.env.CI,
    timeout: 90_000,
  },
});
