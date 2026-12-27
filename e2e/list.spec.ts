import { expect } from "@playwright/test";
import { assignee, change, keyOf, moveTo, open, pick, priority, row, status, token } from "./page";
import { test } from "./sign-in";
import { wire } from "./wire";

test("a person moves and changes a status with the keyboard", async ({ page }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 3);
  await change(key, { status: "Todo" });
  await expect(status(page, key)).toHaveAttribute("title", "Todo");
  await pick(page, "s", "canc");
  await expect(status(page, key)).toHaveAttribute("title", "Canceled");
  await expect(page.getByRole("status")).toBeEmpty();
  await page.reload();
  await expect(status(page, key)).toHaveAttribute("title", "Canceled");
});

test("an edit in one tab appears in the other", async ({ page, context }) => {
  const other = await context.newPage();
  await open(page, "/e2e/issues?group=none&sort=created");
  await open(other, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 4);
  await change(key, { priority: "none" });
  await expect(priority(page, key)).toHaveAttribute("title", "No priority");
  await pick(page, "p", "urgent");
  await expect(priority(page, key)).toHaveAttribute("title", "Urgent", { timeout: 200 });
  await expect(priority(other, key)).toHaveAttribute("title", "Urgent");
});

test("one key assigns the issue to me", async ({ page }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 10);
  await expect(assignee(page, key)).toHaveAttribute("title", /^Change assignee/);
  await page.keyboard.press("i");
  await expect(assignee(page, key)).toHaveAttribute("title", "Ann Okafor");
  await expect(page.getByRole("status")).toBeEmpty();
});

test("a change by an agent appears without a reload", async ({ page }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 5);
  await change(key, { title: "Renamed by an agent" });
  await expect(row(page, key)).toContainText("Renamed by an agent");
  expect(await keyOf(page)).toBe(key);
});

test("the picker changes the issue it opened on, wherever that goes", async ({ page }) => {
  await open(page);
  const key = await moveTo(page, 2);
  await page.keyboard.press("s");
  await expect(page.locator(".picker .target")).toContainText(key);
  await change(key, { status: "Backlog" });
  await expect(status(page, key)).toHaveAttribute("title", "Backlog");
  await page.keyboard.type("done");
  await page.keyboard.press("Enter");
  await page.goto("/e2e/issues?group=none&sort=-updated");
  await expect(status(page, key)).toHaveAttribute("title", "Done");
});

test("a refused edit falls back alone and says why", async ({ page, request }) => {
  const headers = { Authorization: `Bearer ${token}` };
  const statuses = "/api/v1/teams/ENG/statuses";
  await request.post(statuses, { headers, data: { name: "Doomed", category: "started" } });
  await open(page, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 6);
  await change(key, { status: "Todo", priority: "none" });
  await expect(priority(page, key)).toHaveAttribute("title", "No priority");
  let deleted = false;
  await page.route("**/api/v1/issues/*", async (route) => {
    if (!deleted) await request.delete(`${statuses}/Doomed`, { headers });
    deleted = true;
    await route.continue();
  });
  await pick(page, "s", "doomed");
  await pick(page, "p", "low");
  await expect(page.getByRole("alert")).toContainText(`Could not update ${key}:`);
  await expect(status(page, key)).toHaveAttribute("title", "Todo");
  await expect(priority(page, key)).toHaveAttribute("title", "Low");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("alert")).toBeEmpty();
});

test("a cut connection catches up in both directions", async ({ page, baseURL }) => {
  const line = await wire(baseURL!);
  await open(page, `${line.url}/e2e/issues?group=none&sort=created`);
  const theirs = await moveTo(page, 8);
  await page.keyboard.press("k");
  const mine = await keyOf(page);
  await change(mine, { priority: "none" });
  await expect(priority(page, mine)).toHaveAttribute("title", "No priority");

  line.cut();
  await expect(page.getByRole("status")).toContainText("Offline");
  await pick(page, "p", "high");
  await expect(priority(page, mine)).toHaveAttribute("title", "High");
  await expect(page.getByRole("status")).toContainText("Syncing 1 change");
  await change(theirs, { title: "Written while the tab was cut off" });

  line.mend();
  await expect(row(page, theirs)).toContainText("Written while the tab was cut off");
  await expect(page.getByRole("status")).toBeEmpty();
  await page.reload();
  await expect(priority(page, mine)).toHaveAttribute("title", "High");
  line.close();
});

test("an edit whose answer is lost is sent again and made once", async ({ page }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 9);
  await change(key, { priority: "none" });
  await expect(priority(page, key)).toHaveAttribute("title", "No priority");
  const keys: (string | undefined)[] = [];
  await page.route("**/api/v1/issues/*", async (route) => {
    keys.push(route.request().headers()["idempotency-key"]);
    // Playwright's route.fetch() omits Sec-Fetch-Site, which the server's CSRF check requires.
    const headers = { ...route.request().headers(), "sec-fetch-site": "same-origin" };
    const answer = await route.fetch({ headers });
    await (keys.length === 1 ? route.abort() : route.fulfill({ response: answer }));
  });
  await pick(page, "p", "medium");
  await expect.poll(() => keys.length).toBe(2);
  expect(keys[0]).toBe(keys[1]);
  await expect(priority(page, key)).toHaveAttribute("title", "Medium");
});

test("the browser losing the network shows at once, and so does its return", async ({ page, context }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  const key = await moveTo(page, 7);
  const connection = page.getByRole("status");
  await context.setOffline(true);
  await expect(connection).toContainText("Offline", { timeout: 1_000 });
  await context.setOffline(false);
  await expect(connection).toBeEmpty();
  await change(key, { title: "Written after the network came back" });
  await expect(row(page, key)).toContainText("Written after the network came back");
});

test("a page that a new version left behind reloads itself, once, and not over a draft", async ({ page, context }) => {
  await open(page);
  let loads = 0;
  page.on("load", () => loads++);
  const outdated = page.getByText("Update available.");
  // What this page cannot read is what a newer server sends.
  await page.route("**/sync/**", (route) => route.fulfill({ body: '{"unknown": 1}\n' }));
  await page.keyboard.press("c");
  await page.keyboard.type("Half a thought");
  await context.setOffline(true);
  await context.setOffline(false);
  await expect(outdated).toBeVisible();
  // Longer than the page waits between two looks for a moment to reload.
  await page.waitForTimeout(3_000);
  expect(loads).toBe(0);
  await page.getByRole("button", { name: "Discard" }).click();
  await expect.poll(() => loads).toBe(1);
  await expect(outdated).toBeVisible();
  await page.waitForTimeout(3_000);
  expect(loads).toBe(1);
  await page.unroute("**/sync/**");
  await page.getByRole("button", { name: "Reload" }).click();
  await expect(page.locator(".issue").first()).toBeVisible();
});

test("the icon is an image, and a file that is not there is not the page", async ({ request }) => {
  const icon = await request.get("/favicon.svg");
  expect(icon.status()).toBe(200);
  expect(icon.headers()["content-type"]).toBe("image/svg+xml");
  expect((await request.get("/missing-asset.png")).status()).toBe(404);
});

test("the page runs under its content security policy", async ({ page }) => {
  const refused: string[] = [];
  page.on("console", (message) => {
    if (message.text().includes("Content Security Policy")) refused.push(message.text());
  });
  page.on("response", (answer) => {
    if (answer.status() === 404) refused.push(answer.url());
  });
  const answer = await page.request.get("/");
  expect(answer.headers()["content-security-policy"]).toContain("script-src 'self'");
  await open(page);
  await moveTo(page, 3);
  await page.keyboard.press("s");
  await expect(page.locator(".picker")).toBeVisible();
  expect(refused).toEqual([]);
});
