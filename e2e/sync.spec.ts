import { expect } from "@playwright/test";
import { assignee, current, fault, moveTo, open, pick, plain, priority, quiet, row, status } from "./page";
import { wire } from "./wire";
import { test } from "./workspace";

test("a person moves and changes a status with the keyboard", async ({ page, workspace }) => {
  await workspace.ann.issues({ title: "First" }, { title: "Second", status: "Todo" }, { title: "Third" });
  await open(page, plain);
  await moveTo(page, "Second");
  await pick(page, "s", "canc");
  await expect(status(page, "Second")).toHaveAttribute("title", "Canceled");
  await expect.poll(() => workspace.ann.titles("status:Canceled")).toEqual(["Second"]);
  await page.reload();
  await expect(status(page, "Second")).toHaveAttribute("title", "Canceled");
});

test("an edit in one tab appears in the other", async ({ page, context, workspace }) => {
  await workspace.ann.issue("Seen twice", { priority: "low" });
  const other = await context.newPage();
  await open(page, plain);
  await open(other, plain);
  await moveTo(page, "Seen twice");
  await pick(page, "p", "urgent");
  await expect(priority(page, "Seen twice")).toHaveAttribute("title", "Urgent");
  await expect(priority(other, "Seen twice")).toHaveAttribute("title", "Urgent");
});

test("one key assigns the issue to me", async ({ page, workspace }) => {
  await workspace.ann.issues({ title: "Hers" }, { title: "Nobody's" });
  await open(page, plain);
  await moveTo(page, "Hers");
  await page.keyboard.press("i");
  await expect(assignee(page, "Hers")).toHaveAttribute("title", "Ann Okafor");
  await expect.poll(() => workspace.ann.titles("assignee:ann")).toEqual(["Hers"]);
});

test("the picker changes the issue it opened on, wherever that goes", async ({ page, workspace }) => {
  const [, key] = await workspace.ann.issues({ title: "Stays", status: "Todo" }, { title: "Moves", status: "Todo" });
  await open(page);
  await moveTo(page, "Moves");
  await page.keyboard.press("s");
  await expect(page.locator(".picker .target")).toContainText(key);
  await workspace.ann.edit(key, { status: "Backlog" });
  await expect(status(page, "Moves")).toHaveAttribute("title", "Backlog");
  await page.keyboard.type("done");
  await page.keyboard.press("Enter");
  await expect.poll(() => workspace.ann.titles("status:Done")).toEqual(["Moves"]);
});

test("a refused edit falls back alone and says why", async ({ page, workspace }) => {
  await workspace.ann.post("teams/ENG/statuses", { name: "Doomed", category: "started" });
  const key = await workspace.ann.issue("Refused", { status: "Todo" });
  await open(page, plain);
  await moveTo(page, "Refused");
  let deleted = false;
  await page.route("**/api/v1/issues/*", async (route) => {
    if (!deleted) await workspace.ann.delete("teams/ENG/statuses/Doomed");
    deleted = true;
    await route.continue();
  });
  await pick(page, "s", "doomed");
  await pick(page, "p", "low");
  await expect(page.getByRole("alert")).toContainText(`Could not update ${key}:`);
  await expect(status(page, "Refused")).toHaveAttribute("title", "Todo");
  await expect(priority(page, "Refused")).toHaveAttribute("title", "Low");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("alert")).toBeEmpty();
});

test("a cut connection catches up in both directions", async ({ page, workspace }) => {
  const line = await wire(process.env.TOPOS_URL!);
  const [mine, theirs] = await workspace.ann.issues({ title: "Mine" }, { title: "Theirs" });
  await open(page, `${line.url}/${workspace.slug}/${plain}`);
  await moveTo(page, "Mine");
  const connection = page.getByRole("status");

  line.cut();
  await expect(connection).toContainText("Offline");
  await pick(page, "p", "high");
  await expect(priority(page, "Mine")).toHaveAttribute("title", "High");
  await expect(connection).toContainText("Syncing 1 change");
  await workspace.agent.edit(theirs, { title: "Written while the tab was cut off" });
  expect((await workspace.ann.read(mine)).priority).toBe("none");

  line.mend();
  await expect(row(page, "Written while the tab was cut off")).toBeVisible();
  await expect(connection).toBeEmpty();
  expect((await workspace.ann.read(mine)).priority).toBe("high");
  line.close();
});

test("an edit whose answer is lost is sent again with the same key, and is one change", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("Sent twice");
  await open(page, plain);
  await moveTo(page, "Sent twice");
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
  await expect(priority(page, "Sent twice")).toHaveAttribute("title", "Medium");
  const { items } = await workspace.ann.get(`changes?after=0&issue=${key}`);
  expect(items.filter((change: { op: string }) => change.op === "update")).toHaveLength(1);
});

test("the browser losing the network shows at once, and so does its return", async ({ page, context, workspace }) => {
  const key = await workspace.ann.issue("Before");
  await open(page, plain);
  const connection = page.getByRole("status");
  await context.setOffline(true);
  await expect(connection).toContainText("Offline");
  await context.setOffline(false);
  await expect(connection).toBeEmpty();
  await workspace.agent.edit(key, { title: "Written after the network came back" });
  await expect(row(page, "Written after the network came back")).toBeVisible();
});

test("a read that the server fails says so, and does not load for ever", async ({ page, workspace }) => {
  await workspace.ann.issue("Not readable");
  await open(page, plain);
  await page.route("**/api/v1/issues?*", fault);
  await page.goto("trash");
  await expect(page.getByRole("alert").filter({ hasText: "Could not load the trash" })).toBeVisible();
  await expect(page.getByRole("main")).not.toContainText("Loading");
});

test("a page that a new version left behind reloads itself, once, and not over a draft", async ({
  page,
  context,
  workspace,
}) => {
  await workspace.ann.issue("Here before");
  // The page looks for a moment to reload from time to time.
  await page.clock.install();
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
  await page.clock.runFor(60_000);
  expect(loads).toBe(0);
  await page.getByRole("button", { name: "Discard" }).click();
  await page.clock.runFor(60_000);
  await expect.poll(() => loads).toBe(1);
  await expect(outdated).toBeVisible();
  await page.clock.runFor(60_000);
  expect(loads).toBe(1);
  await page.unroute("**/sync/**");
  await page.getByRole("button", { name: "Reload" }).click();
  await expect(page.locator(".issue").first()).toBeVisible();
});

test("the page runs under its content security policy, which stops a script in it", async ({ page, workspace }) => {
  await workspace.ann.issue("Under a policy");
  await quiet(page);
  const refused: string[] = [];
  page.on("console", (message) => {
    if (message.text().includes("Content Security Policy")) refused.push(message.text());
  });
  page.on("response", (answer) => {
    if (answer.status() === 404) refused.push(answer.url());
  });
  await open(page);
  await moveTo(page, "Under a policy");
  await expect(current(page)).toHaveCount(1);
  await page.keyboard.press("s");
  await expect(page.locator(".picker")).toBeVisible();
  expect(refused).toEqual([]);
  await page.evaluate(() => {
    const script = document.createElement("script");
    script.textContent = "window.injected = true";
    document.body.append(script);
  });
  await expect.poll(() => refused.length).toBe(1);
  expect(await page.evaluate(() => "injected" in window)).toBe(false);
});
