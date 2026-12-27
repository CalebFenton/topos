import os from "node:os";
import { type Page, chromium } from "@playwright/test";
import { signedIn } from "./sign-in.ts";

const url = process.env.TOPOS_URL!;
const headers = { Authorization: `Bearer ${process.env.TOPOS_TOKEN}` };
const load = () => os.loadavg()[0].toFixed(0);

function watchFrames() {
  const state = { gaps: [] as number[], holes: 0, last: performance.now() };
  Object.assign(window, { frames: state });
  const covered = (y: number) => document.elementFromPoint(300, y)?.closest(".issue, .heading") != null;
  const tick = () => {
    const now = performance.now();
    state.gaps.push(now - state.last);
    state.last = now;
    if (![60, 300, 560, 790].every(covered)) state.holes++;
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}

async function keyPress() {
  const times: number[] = [];
  const current = () => document.querySelector(".issue.current")?.id;
  for (let n = 0; n < 60; n++) {
    const before = current();
    const pressed = performance.now();
    const init = { key: "j", code: "KeyJ", bubbles: true, cancelable: true, repeat: true };
    document.body.dispatchEvent(new KeyboardEvent("keydown", init));
    while (current() === before && performance.now() - pressed < 1000) {
      const channel = new MessageChannel();
      channel.port2.postMessage(0);
      await new Promise((resolve) => (channel.port1.onmessage = resolve));
    }
    times.push(performance.now() - pressed);
    await new Promise((resolve) => setTimeout(resolve, 30));
  }
  return times;
}

async function palette() {
  const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
  const init = { key: "k", code: "KeyK", ctrlKey: true, bubbles: true, cancelable: true };
  document.body.dispatchEvent(new KeyboardEvent("keydown", init));
  await new Promise((resolve) => setTimeout(resolve, 300));
  const input = document.querySelector<HTMLInputElement>("dialog input")!;
  const times: number[] = [];
  for (const letter of "issue number 77") {
    input.value += letter;
    const typed = performance.now();
    input.dispatchEvent(new InputEvent("input", { bubbles: true }));
    await frame();
    times.push(performance.now() - typed);
    await frame();
  }
  return times;
}

const at = (sorted: number[], part: number) =>
  sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * part))].toFixed(1);

async function measure(page: Page, what: string, act: () => Promise<unknown>) {
  await page.evaluate(() => Object.assign((window as any).frames, { gaps: [], holes: 0 }));
  await act();
  const frames = await page.evaluate(() => (window as any).frames);
  frames.gaps.sort((a: number, b: number) => a - b);
  console.log(
    `  ${what}: frame ${at(frames.gaps, 0.5)} ms median, ${at(frames.gaps, 0.95)} at 95%, ` +
      `${at(frames.gaps, 1)} worst; ${frames.holes} of ${frames.gaps.length} with a hole; load ${load()}`,
  );
}

async function agent(page: Page, seconds: number) {
  const page1 = await page.request.get(`${url}/api/v1/issues?limit=200&fields=key`, { headers });
  const keys = (await page1.json()).items.map((issue: { key: string }) => issue.key);
  const statuses = ["Todo", "In Progress", "In Review", "Done"];
  for (let n = 0; n < seconds * 10; n++) {
    const data = { status: statuses[n % 4], priority: n % 8 < 4 ? "high" : "low" };
    void page.request.patch(`${url}/api/v1/issues/${keys[n % keys.length]}`, { headers, data });
    await page.waitForTimeout(100);
  }
}

const browser = await chromium.launch();
const ann = await browser.newContext({ baseURL: url, viewport: { width: 1280, height: 800 } });
await signedIn(ann, "ann@example.com");
for (const slower of [1, 4]) {
  const page = await ann.newPage();
  const devtools = await page.context().newCDPSession(page);
  await devtools.send("Emulation.setCPUThrottlingRate", { rate: slower });
  const started = Date.now();
  await page.goto("/e2e/issues");
  await page.locator(".issue").first().waitFor({ timeout: 300_000 });
  const opened = Date.now() - started;
  const count = await page.locator("header .count").innerText();
  console.log(`Processor slowed ${slower} times: ${count} issues shown after ${opened} ms; load ${load()}`);
  await page.evaluate(watchFrames);
  const presses = (await page.evaluate(keyPress)).sort((a, b) => a - b);
  console.log(`  J to the new row: ${at(presses, 0.5)} ms median, ${at(presses, 0.95)} at 95%; load ${load()}`);
  await page.mouse.move(600, 400);
  await measure(page, "scrolling with the wheel", async () => {
    for (let turn = 0; turn < 120; turn++) {
      await page.mouse.wheel(0, 400);
      await page.waitForTimeout(8);
    }
  });
  await measure(page, "jumping with the scroll bar", async () => {
    for (let jump = 0; jump < 40; jump++) {
      await page.locator(".scroller").evaluate((list, y) => list.scrollTo(0, y), jump * 80_000);
      await page.waitForTimeout(16);
    }
  });
  await page.keyboard.press("Home");
  await measure(page, "ten changes a second", () => agent(page, 5));
  await measure(page, "ten changes a second while J is held", async () => {
    const changing = agent(page, 5);
    for (let press = 0; press < 150; press++) {
      await page.keyboard.press("j");
      await page.waitForTimeout(25);
    }
    await changing;
  });
  const typed = (await page.evaluate(palette)).sort((a, b) => a - b);
  console.log(
    `  a letter in the palette to its issues: ${at(typed, 0.5)} ms median, ${at(typed, 1)} worst; load ${load()}`,
  );
  await page.close();
}
await browser.close();
