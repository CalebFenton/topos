import { type Page, expect } from "@playwright/test";
import { fault, open, palette } from "./page";
import { test } from "./workspace";

type Event = { occurredAt: string; eventName: string; properties: Record<string, unknown> };

/** Takes what the page tells of itself, in place of the server. */
async function listen(page: Page) {
  const events: Event[] = [];
  const headers: Record<string, string>[] = [];
  await page.route("**/api/v1/telemetry", async (route) => {
    headers.push(route.request().headers());
    events.push(...route.request().postDataJSON().events);
    await route.fulfill({ status: 204 });
  });
  const of = (name: string) => events.filter((event) => event.eventName === name).map((event) => event.properties);
  return { events, headers, of };
}

test("a search without a match and a draft that is left reach the server", async ({ page, workspace }) => {
  const told = await listen(page);
  await page.goto("inbox");
  await expect(page.getByText("No unread notifications.")).toBeVisible();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("zeppelin fuel");
  await expect(palette(page)).toContainText("No matches for “zeppelin fuel”.");
  await page.keyboard.press("Escape");
  await page.keyboard.press("c");
  await page.keyboard.type("Half a thought");
  await page.keyboard.press("Escape");

  await expect.poll(() => told.of("new_issue")).toHaveLength(1);
  expect(told.of("chooser")).toEqual([{ chooser: "Search or run a command", query: "zeppelin fuel", shown: 0 }]);
  const [draft] = told.of("new_issue");
  expect(draft).toEqual({ outcome: "abandoned", similarShown: 0, similarOpened: 0, durationMs: expect.any(Number) });
  expect(told.of("command")).toEqual([
    { command: "Palette", trigger: "key", acted: true },
    { command: "NewIssue", trigger: "key", acted: true },
  ]);
  expect(told.of("page")).toEqual([{ screen: "inbox" }]);
  expect(told.of("link")).toEqual([{ state: "loaded", durationMs: expect.any(Number), issues: 0 }]);
  for (const { occurredAt } of told.events) expect(Date.parse(occurredAt)).toBeGreaterThan(Date.now() - 120_000);

  const session = told.headers[0]["topos-client-session"];
  expect(session).toMatch(/^page:[0-9a-f-]{36}$/);
  for (const headers of told.headers) {
    expect(headers).toMatchObject({
      "topos-client-surface": "web",
      "topos-client-session": session,
      "topos-workspace": workspace.slug,
    });
  }
});

test("a pick, a filter and a choice between two texts reach the server", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("Told about", { description: "Old." });
  const told = await listen(page);
  await open(page, "issues?group=none");
  await page.keyboard.press("f");
  await page.keyboard.type("told");
  await expect(page).toHaveURL(/filter=told/);
  await expect
    .poll(() => told.of("page"))
    .toContainEqual(expect.objectContaining({ screen: "issues", filter: "told" }));
  // A letter is no visit of its own.
  expect(told.of("page").length).toBeLessThan(4);

  await page.goto(`issue/${key}`);
  await expect(page.locator(".description .markdown")).toHaveText("Old.");
  await page.keyboard.press("p");
  await page.keyboard.type("urgent");
  await page.keyboard.press("Enter");
  await page.keyboard.press("e");
  await page.getByRole("textbox", { name: "Description" }).fill("Mine.");
  await page.route("**/api/v1/issues/*", async (route) => {
    if (route.request().method() === "PATCH") {
      await workspace.agent.edit(key, { description: "Theirs.", descriptionVersion: 1 });
    }
    await route.fallback();
  });
  await page.keyboard.press("Control+Enter");
  await page.getByRole("button", { name: "Keep saved text" }).click();
  await expect.poll(() => told.of("autosave")).toHaveLength(2);
  expect(told.of("autosave")).toEqual([{ outcome: "conflict" }, { outcome: "conflict", resolution: "discarded" }]);
  expect(told.of("chooser")).toEqual([{ chooser: "Change priority", query: "urgent", shown: 1, picked: 0 }]);
});

test("a page that ended in a fault tells of it at the next load", async ({ page }) => {
  const fault = { message: "it broke", location: "crates/web/src/main.rs:1:1" };
  const event = { occurredAt: "2027-01-04T10:00:00Z", eventName: "fault", properties: fault };
  await page.addInitScript((event) => {
    if (sessionStorage.getItem("seeded")) return;
    sessionStorage.setItem("seeded", "yes");
    localStorage.setItem("fault", JSON.stringify(event));
  }, event);
  const told = await listen(page);
  await page.goto("inbox");
  await expect.poll(() => told.of("fault")).toEqual([fault]);
  expect(told.events[0]).toEqual(event);
  expect(await page.evaluate(() => localStorage.getItem("fault"))).toBeNull();
});

test("a server that does not take the events disturbs nobody", async ({ page, workspace }) => {
  await workspace.ann.issue("Here before");
  let sent = 0;
  await page.route("**/api/v1/telemetry", (route) => {
    sent += 1;
    return fault(route);
  });
  await open(page);
  await expect.poll(() => sent).toBeGreaterThan(0);
  await expect(page.locator(".refusals")).toBeEmpty();
  await expect(page.getByRole("status")).toBeEmpty();
});

test("a real telemetry batch is accepted by the server", async ({ page }) => {
  const recorded = page.waitForResponse(
    (response) => response.url().endsWith("/api/v1/telemetry") && response.request().method() === "POST",
  );
  await page.goto("inbox");
  await expect(page.getByText("No unread notifications.")).toBeVisible();
  const response = await recorded;
  expect(response.status()).toBe(204);
  expect(response.request().postDataJSON().events.length).toBeGreaterThanOrEqual(2);
});
