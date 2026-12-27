import { type Page, expect } from "@playwright/test";
import { active, change, current, moveTo, open, pick, row, status, token, topos } from "./page";
import { caller, signIn, test } from "./sign-in";

const headers = { Authorization: `Bearer ${token}` };
const filter = (page: Page) => page.getByRole("combobox", { name: "Filter" });
const keys = (page: Page) => page.locator(".issue .key").allInnerTexts();
const sidebar = (page: Page) => page.getByRole("navigation", { name: "Navigation" });
const column = (page: Page, name: string) => page.getByRole("region", { name });
const statusOf = async (key: string) => JSON.parse(await topos("issue", "view", key, "--fields", "status")).status;

test("a list starts with what is under way and what is next", async ({ page }) => {
  await open(page, active);
  await expect(page.locator(".heading h2").first()).toHaveText("In Review");
  await expect(page).toHaveTitle(/All issues · Topos$/);
  await page.getByRole("link", { name: "Backlog" }).click();
  await expect(page.locator(".heading h2")).toHaveText(["Backlog"]);
  await sidebar(page).getByRole("link", { name: "Engineering" }).click();
  await expect(page).toHaveURL(/filter=team:ENG%20category:started,unstarted$/);
  await page.goBack();
  await expect(page.locator(".heading h2")).toHaveText(["Backlog"]);
});

test("a typed filter survives a reload and says what the API says", async ({ page, request }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  await page.keyboard.press("f");
  await page.keyboard.type("status:rev");
  await page.keyboard.press("Tab");
  await expect(filter(page)).toHaveValue('status:"In Review"');
  await page.keyboard.type(',todo -priority:none -"c# & d" "issue n"');
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/filter=/);
  const text = 'status:"In Review",todo -priority:none -"c# & d" "issue n"';
  const answer = await request.get("/api/v1/issues", {
    headers,
    params: { filter: text, sort: "created", limit: 200 },
  });
  const expected = (await answer.json()).items.map((issue: { key: string }) => issue.key);
  expect(expected.length).toBeGreaterThan(2);
  await expect.poll(() => keys(page)).toEqual(expected);
  await page.reload();
  await expect(filter(page)).toHaveValue(text);
  await expect.poll(() => keys(page)).toEqual(expected);
  await page.keyboard.press("j");
  await expect(current(page)).toHaveCount(1);
  await page.goBack();
  await expect(filter(page)).toHaveValue("");
});

test("a filter that cannot be read says what could stand there", async ({ page }) => {
  await page.goto(`/e2e/issues?filter=status:Revue`);
  await expect(page.locator(".wrong")).toContainText('No status "Revue"');
  await expect(page.locator(".wrong")).toContainText("In Review");
  await expect(page.locator(".issue")).toHaveCount(0);
});

test("a view is there for every tab, and one key brings a deleted one back", async ({ page, context }) => {
  const other = await context.newPage();
  await open(other);
  await open(page, "/e2e/issues?filter=priority:urgent&layout=board");
  await page.getByRole("button", { name: "Save view" }).click();
  await page.keyboard.type("On fire");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "On fire" })).toBeVisible();
  const shared = sidebar(other).getByRole("link", { name: "On fire" });
  await shared.click();
  await expect(other.locator(".board .card").first()).toBeVisible();
  expect(await topos("call", "list_views")).toMatch(
    /"name":"On fire","filter":"priority:urgent","sort":"priority","group_by":"\w+","layout":"board"/,
  );

  await filter(page).fill("priority:urgent,high");
  await expect(filter(other)).toHaveValue("priority:urgent");
  await page.getByRole("button", { name: "Update view" }).click();
  await expect(filter(other)).toHaveValue("priority:urgent,high");

  await page.getByRole("button", { name: "Display" }).click();
  await page.getByRole("button", { name: "Delete view" }).click();
  await expect(shared).toHaveCount(0);
  await expect(page.getByText("Deleted view “On fire”.")).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(shared).toBeVisible();
  await topos("call", "delete_view", "view=on fire", "--yes");
});

test("a card that the pointer moves changes the status for everyone", async ({ page, context }) => {
  const other = await context.newPage();
  await open(other, "/e2e/issues?group=none&sort=created");
  await open(page, "/e2e/issues?layout=board");
  const card = column(page, "Todo").locator(".card").first();
  const key = await card.locator(".key").innerText();
  const from = (await card.boundingBox())!;
  const to = (await column(page, "In Progress").boundingBox())!;
  await page.mouse.move(from.x + 40, from.y + 40);
  await page.mouse.down();
  await page.mouse.move(to.x + 60, to.y + 200, { steps: 8 });
  await expect(page.locator(".held")).toBeVisible();
  await page.mouse.up();
  await expect(column(page, "In Progress").locator(".card.current .key")).toHaveText(key);
  await expect(status(other, key)).toHaveAttribute("title", "In Progress");
  await expect.poll(() => statusOf(key)).toBe("In Progress");
  await page.keyboard.press("Control+z");
  await expect.poll(() => statusOf(key)).toBe("Todo");
});

test("a card moves with the keys", async ({ page }) => {
  await open(page, "/e2e/issues?layout=board");
  await page.keyboard.press("j");
  await page.keyboard.press("ArrowRight");
  const inTodo = column(page, "Todo").locator(".card.current .key");
  const key = await inTodo.innerText();
  await page.keyboard.press("Shift+ArrowRight");
  await expect(column(page, "In Progress").locator(".card.current .key")).toHaveText(key);
  await expect.poll(() => statusOf(key)).toBe("In Progress");
  await page.keyboard.press("Shift+ArrowLeft");
  await expect(inTodo).toHaveText(key);
  await expect.poll(() => statusOf(key)).toBe("Todo");
});

test("one key takes back a change of many issues, but not what came after it", async ({ page }) => {
  const name = `Sweep ${Date.now()}`;
  const before = ["Backlog", "Todo", "In Review", "Backlog", "Todo", "In Review"];
  const all = before.map((status, n) => ({ team: "ENG", title: `${name} ${n}`, status }));
  await topos("issue", "create-many", JSON.stringify(all));
  const statuses = async () => {
    const found = await topos("issue", "list", `"${name}"`, "--sort", "created", "--fields", "status", "--json");
    return JSON.parse(found).items.map((issue: { status: string }) => issue.status);
  };
  await open(page, `/e2e/issues?group=none&sort=created&filter=${encodeURIComponent(`"${name}"`)}`);
  await expect(page.locator("header .count")).toHaveText("6");
  await page.keyboard.press("Control+a");
  await expect(page.getByText("6 selected")).toBeVisible();
  await pick(page, "s", "done");
  await expect(page.getByText("Changed 6 issues.")).toBeVisible();
  await expect.poll(statuses).toEqual(before.map(() => "Done"));
  const key = await page.locator(".issue .key").first().innerText();
  await change(key, { status: "Canceled" });
  await expect(status(page, key)).toHaveAttribute("title", "Canceled");
  await page.keyboard.press("Control+z");
  await expect(page.getByText("1 skipped because it changed since")).toBeVisible();
  await expect.poll(statuses).toEqual(["Canceled", ...before.slice(1)]);
});

test("one key puts a label on the selected issues, and again takes it off", async ({ page }) => {
  await topos("call", "create_label", "name=flaky").catch(() => "it is there from the last run");
  await open(page, "/e2e/issues?group=none&sort=created");
  const first = await moveTo(page, 3);
  await page.keyboard.press("x");
  await page.keyboard.press("Shift+J");
  await expect(page.getByText("2 selected")).toBeVisible();
  await pick(page, "l", "flaky");
  await page.keyboard.press("Escape");
  await expect(row(page, first).locator(".labels")).toHaveText("flaky");
  await expect(page.locator(".issue .labels", { hasText: "flaky" })).toHaveCount(2);
  await expect.poll(() => topos("issue", "list", "label:flaky")).toContain(first);
  await filter(page).fill("label:fla");
  await page.keyboard.press("Tab");
  await expect(page.locator("header .count")).toHaveText("2");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Control+a");
  await pick(page, "l", "flaky");
  await page.keyboard.press("Escape");
  await expect(page.getByText("No matching issues.")).toBeVisible();
  await expect.poll(() => topos("issue", "list", "label:flaky")).not.toContain(first);
});

test("an issue goes to another place in the manual order, by pointer and by key", async ({ page }) => {
  const name = `Order ${Date.now()}`;
  for (const n of [1, 2, 3, 4]) await topos("issue", "create", `${name} ${n}`, "--team", "ENG");
  const titles = () => page.locator(".issue .title").allInnerTexts();
  const order = async () => (await titles()).map((title) => title.slice(-1)).join("");
  await open(page, `/e2e/issues?group=none&sort=rank&filter=${encodeURIComponent(`"${name}"`)}`);
  await expect.poll(order).toBe("1234");
  const line = async (n: number) => (await page.locator(".issue").nth(n).boundingBox())!;
  const [from, to] = [await line(3), await line(1)];
  await page.mouse.move(from.x + 500, from.y + 15);
  await page.mouse.down();
  await page.mouse.move(to.x + 500, to.y + 4, { steps: 8 });
  await expect(page.locator(".line-of-drop")).toBeVisible();
  await page.mouse.up();
  await expect.poll(order).toBe("1423");
  await page.keyboard.press("Control+Shift+ArrowDown");
  await expect.poll(order).toBe("1243");
  const stored = async () => {
    const rows = await topos("issue", "list", name, "--sort", "rank", "--fields", "title", "--json");
    return [...rows.matchAll(/ (\d)"/g)].map((match) => match[1]).join("");
  };
  await expect.poll(stored).toBe("1243");
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");
  await expect.poll(order).toBe("1234");
  await expect.poll(stored).toBe("1234");
});

test("one key moves issues to the trash, and one brings them back", async ({ page }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  const first = await moveTo(page, 12);
  await page.keyboard.press("Shift+J");
  const second = await current(page).locator(".key").innerText();
  await page.keyboard.press("Control+Backspace");
  await expect(page.getByText("Moved 2 issues to trash.")).toBeVisible();
  await expect(row(page, first)).toHaveCount(0);
  await expect.poll(() => topos("issue", "list", "trashed:yes")).toContain(second);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(row(page, first)).toBeVisible();
  await expect(row(page, second)).toBeVisible();
  await expect(page.getByRole("button", { name: "Undo" })).toHaveCount(0);

  // A later change takes the button away: it would take back that one.
  await page.keyboard.press("Control+Backspace");
  await expect(page.getByRole("button", { name: "Undo" })).toBeVisible();
  await pick(page, "p", "low");
  await expect(page.getByRole("button", { name: "Undo" })).toHaveCount(0);
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");

  await topos("issue", "delete", first);
  await expect(row(page, first)).toHaveCount(0);
  await sidebar(page).getByRole("link", { name: "Trash" }).click();
  await page.locator(".item", { hasText: first }).getByRole("button", { name: "Restore" }).click();
  await expect(page.locator(".item", { hasText: first })).toHaveCount(0);
  await expect.poll(() => topos("issue", "list", "trashed:yes")).not.toContain(first);
});

test("a project and a cycle have their lists", async ({ page }) => {
  const name = `Goal, ${Date.now()}`;
  await topos("project", "create", name, "--team", "ENG", "--status", "started");
  await topos("call", "update_team", "team=ENG", `cycles={"weeks": 2, "starts_on": "2026-01-05", "time_zone": "UTC"}`);
  await open(page, "/e2e/issues?group=none&sort=created&filter=team:ENG%20category:backlog");
  await moveTo(page, 1);
  for (let more = 0; more < 2; more++) await page.keyboard.press("Shift+J");
  await pick(page, "Shift+P", name);
  await expect(page.getByText("Changed 3 issues.")).toBeVisible();
  await pick(page, "Shift+C", "active");
  await expect(page.getByText("Changed 3 issues.")).toBeVisible();
  await page.getByRole("link", { name: "This cycle" }).click();
  await expect(page.locator("header .count").first()).toHaveText(/^\d+$/);
  const inCycle = Number(await page.locator("header .count").first().innerText());
  const listed = await topos("issue", "list", "team:ENG", "cycle:active", "--json");
  expect(JSON.parse(listed).items.length).toBe(inCycle);

  await sidebar(page).getByRole("link", { name }).click();
  await expect(page.getByRole("heading", { name })).toBeVisible();
  await expect(page.locator("header .done")).toHaveText(/\/3$/);
  await page.getByRole("button", { name: "Add to favorites" }).click();
  await expect(sidebar(page).getByRole("link", { name })).toHaveCount(2);
  await page.getByRole("link", { name: /^All 3$/ }).click();
  await expect(page.locator(".issue")).toHaveCount(3);
  await sidebar(page).getByRole("link", { name: "All projects" }).click();
  await page.locator(".item", { hasText: name }).getByRole("link").click();
  await expect(page.getByRole("heading", { name })).toBeVisible();
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");
  await expect.poll(() => topos("issue", "list", `project:"${name}"`)).not.toContain("ENG-");
});

test("a favorite shows in the person's other tab at once, and in nobody else's", async ({ page, context, browser }) => {
  const list = "/e2e/issues?group=none&sort=created";
  await page.goto("/e2e/settings/people");
  await page.getByLabel("Email addresses").fill("cleo@example.com");
  await page.getByRole("button", { name: "Invite" }).click();
  await expect(page.getByRole("cell", { name: "cleo@example.com", exact: true })).toBeVisible();
  const cleo = await (await browser.newContext({ extraHTTPHeaders: caller() })).newPage();
  await cleo.goto("/");
  await signIn(cleo, "cleo@example.com");
  await cleo.getByLabel("Display name").fill("Cleo Marsh");
  await cleo.getByRole("button", { name: "Join" }).click();
  await expect(cleo.getByText("No unread notifications.")).toBeVisible();
  await open(cleo, list);

  // Keep the second tab unfocused to verify background sync.
  const other = await context.newPage();
  await open(other, list);
  await page.bringToFront();
  await open(page, list);
  const key = await moveTo(page, 7);
  const line = (tab: Page) => sidebar(tab).getByRole("link", { name: key });
  await page.keyboard.press("Shift+f");
  await expect(line(page)).toBeVisible();
  await expect(line(other)).toBeVisible();
  await expect.poll(() => topos("call", "list_favorites")).toContain('"object":"issue"');
  // Sync barrier: once Cleo sees the title edit, the earlier favorite event has already passed.
  await change(key, { title: "Kept at hand by Ann" });
  await expect(row(cleo, key)).toContainText("Kept at hand by Ann");
  await expect(line(cleo)).toHaveCount(0);
  await page.reload();
  await expect(line(page)).toBeVisible();

  await page.keyboard.press("j");
  await moveTo(page, 7);
  await page.keyboard.press("Shift+f");
  await expect(line(page)).toHaveCount(0);
  await expect(line(other)).toHaveCount(0);
  await cleo.context().close();
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 375, height: 700 }, hasTouch: true });

  test("a person finds a list and changes a status", async ({ page }) => {
    await open(page, "/e2e/issues?group=none&sort=created");
    const wide = await page.evaluate(() => document.documentElement.scrollWidth);
    expect(wide).toBe(375);
    await expect(sidebar(page)).toBeHidden();
    const key = await page.locator(".issue .key").nth(10).innerText();
    await status(page, key).tap();
    await page.locator(".picker li", { hasText: "In Progress" }).tap();
    await expect(status(page, key)).toHaveAttribute("title", "In Progress");
    await expect(row(page, key).locator(".title")).toBeVisible();
    await page.getByRole("button", { name: "Menu" }).tap();
    await sidebar(page).getByRole("link", { name: "Engineering" }).tap();
    await expect(sidebar(page)).toBeHidden();
    await expect(page.getByRole("heading", { name: "Engineering" })).toBeVisible();
    await expect.poll(() => statusOf(key)).toBe("In Progress");

    const description = "- [ ] " + "a long line of words ".repeat(12) + "\\n\\n`" + "x".repeat(90) + "`";
    await topos(
      "issue",
      "edit",
      key,
      "--title",
      `${"Wide ".repeat(30)}title`,
      "--description",
      description,
      "--description-version",
      "1",
    );
    await topos("comment", "create", key, "y".repeat(120));
    for (const path of [
      "issues",
      `issue/${key}`,
      "inbox",
      "projects",
      "trash",
      "settings",
      "settings/people",
      "settings/tokens",
    ]) {
      await page.goto(`/e2e/${path}`);
      await expect(page.getByRole("main")).not.toContainText("Loading");
      await expect(page.getByRole("button", { name: "Menu" })).toBeVisible();
      const over = await page.evaluate(() =>
        [document.documentElement, document.querySelector("main")!].map((box) => box.scrollWidth - box.clientWidth),
      );
      expect(over, path).toEqual([0, 0]);
    }

    await page.goto("/e2e/settings");
    const last = (await page.locator("header nav a").last().boundingBox())!;
    expect(last.x + last.width).toBeLessThanOrEqual(375);
  });
});
