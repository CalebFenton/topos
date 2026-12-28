import { type Page, expect } from "@playwright/test";
import { active, moveTo, open, pick, plain, row, sidebar, status } from "./page";
import { type Workspace, test } from "./workspace";

const filter = (page: Page) => page.getByRole("combobox", { name: "Filter" });
const titles = (page: Page) => page.locator(".issue .title").allInnerTexts();
const count = (page: Page) => page.locator("header .count").first();
const statusOf = async (workspace: Workspace, key: string) => (await workspace.ann.read(key)).status;

test("a list starts with what is under way, and its tabs keep the team", async ({ page, workspace }) => {
  await workspace.ann.issues(
    { title: "Next", status: "Todo" },
    { title: "Some day", status: "Backlog" },
    { title: "Almost", status: "In Review" },
  );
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

test("a filter in any order and spelling has the title and the tabs of its list", async ({ page, workspace }) => {
  await workspace.ann.issue("Fix the login", { status: "Todo" });
  await open(page, "issues?filter=login%20team:eng%20category:unstarted,started");
  await expect(page.getByRole("heading", { name: "Engineering", exact: true })).toBeVisible();
  const tabs = page.locator("header .stages");
  await expect(tabs.locator(".here")).toHaveText("Active");
  await tabs.getByRole("link", { name: "All", exact: true }).click();
  await expect(filter(page)).toHaveValue("login team:eng");
  await expect(row(page, "Fix the login")).toBeVisible();
});

test("a typed filter finds what the API finds, and survives a reload", async ({ page, workspace }) => {
  const common = { priority: "high" };
  await workspace.ann.issues(
    { title: "Issue in review", status: "In Review", ...common },
    { title: "Issue to do", status: "Todo", ...common },
    { title: "Issue without a priority", status: "Todo" },
    { title: "Issue about c# & d", status: "Todo", ...common },
    { title: "Something else", status: "Todo", ...common },
  );
  await open(page, plain);
  await page.keyboard.press("f");
  await page.keyboard.type("status:rev");
  await page.keyboard.press("Tab");
  await expect(filter(page)).toHaveValue('status:"In Review"');
  await page.keyboard.type(',todo -priority:none -"c# & d" "issue"');
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/filter=/);
  const text = 'status:"In Review",todo -priority:none -"c# & d" "issue"';
  const expected = ["Issue in review", "Issue to do"];
  expect(await workspace.ann.titles(text)).toEqual(expected);
  await expect.poll(() => titles(page)).toEqual(expected);
  await page.reload();
  await expect(filter(page)).toHaveValue(text);
  await expect.poll(() => titles(page)).toEqual(expected);
  await page.goBack();
  await expect(filter(page)).toHaveValue("");
});

test("a filter that cannot be read says what could stand there", async ({ page }) => {
  await page.goto("issues?filter=status:Revue");
  await expect(page.locator(".wrong")).toContainText('No status "Revue"');
  await expect(page.locator(".wrong")).toContainText("In Review");
  await expect(page.locator(".issue")).toHaveCount(0);
});

test("a view that a person saves and updates is there for every tab", async ({ page, context, workspace }) => {
  await workspace.ann.issue("Burning", { priority: "urgent" });
  const other = await context.newPage();
  await open(other);
  await open(page, "issues?filter=priority:urgent&layout=board");
  await page.getByRole("button", { name: "Save view" }).click();
  await page.keyboard.type("On fire");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "On fire" })).toBeVisible();
  await sidebar(other).getByRole("link", { name: "On fire" }).click();
  await expect(other.locator(".board .card").first()).toBeVisible();
  const { items } = await workspace.ann.get("views");
  expect(items).toMatchObject([{ name: "On fire", filter: "priority:urgent", sort: "priority", layout: "board" }]);

  await filter(page).fill("priority:urgent,high");
  await expect(filter(other)).toHaveValue("priority:urgent");
  await page.getByRole("button", { name: "Update view" }).click();
  await expect(filter(other)).toHaveValue("priority:urgent,high");
});

test("one key brings a deleted view back", async ({ page, workspace }) => {
  const view = await workspace.ann.post("views", { name: "On fire", filter: "priority:urgent" });
  await page.goto(`issues?view=${view.id}`);
  await page.getByRole("button", { name: "Display" }).click();
  await page.getByRole("button", { name: "Delete view" }).click();
  const link = sidebar(page).getByRole("link", { name: "On fire" });
  await expect(link).toHaveCount(0);
  await expect(page.getByText("Deleted view “On fire”.")).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(link).toBeVisible();
  expect((await workspace.ann.get("views")).items).toMatchObject([{ id: view.id }]);
});

test("one key takes back a change of many issues, but not what came after it", async ({ page, workspace }) => {
  const before = ["Backlog", "Todo", "In Review", "Backlog", "Todo", "In Review"];
  const [first] = await workspace.ann.issues(...before.map((state, n) => ({ title: `Sweep ${n}`, status: state })));
  const statuses = async () => {
    const { items } = await workspace.ann.get("issues?sort=created");
    return items.map((issue: { status: string }) => issue.status);
  };
  await open(page, plain);
  await page.keyboard.press("Control+a");
  await expect(page.getByText("6 selected")).toBeVisible();
  await pick(page, "s", "done");
  await expect(page.getByText("Changed 6 issues.")).toBeVisible();
  await expect.poll(statuses).toEqual(before.map(() => "Done"));
  await workspace.agent.edit(first, { status: "Canceled" });
  await expect(status(page, "Sweep 0")).toHaveAttribute("title", "Canceled");
  await page.keyboard.press("Control+z");
  await expect(page.getByText("1 skipped because it changed since")).toBeVisible();
  await expect.poll(statuses).toEqual(["Canceled", ...before.slice(1)]);
});

test("one key puts a label on the selected issues, and again takes it off", async ({ page, workspace }) => {
  await workspace.ann.post("labels", { name: "flaky" });
  await workspace.ann.issues({ title: "One" }, { title: "Two" }, { title: "Three" });
  await open(page, plain);
  await moveTo(page, "Two");
  await page.keyboard.press("x");
  await page.keyboard.press("Shift+J");
  await expect(page.getByText("2 selected")).toBeVisible();
  await pick(page, "l", "flaky");
  await page.keyboard.press("Escape");
  await expect(page.locator(".issue .labels", { hasText: "flaky" })).toHaveCount(2);
  await expect.poll(() => workspace.ann.titles("label:flaky")).toEqual(["Two", "Three"]);
  await pick(page, "l", "flaky");
  await page.keyboard.press("Escape");
  await expect(page.locator(".issue .labels", { hasText: "flaky" })).toHaveCount(0);
  await expect.poll(() => workspace.ann.titles("label:flaky")).toEqual([]);
});

test("an issue goes to another place in the manual order, by pointer and by key", async ({ page, workspace }) => {
  const all = ["Order 1", "Order 2", "Order 3", "Order 4"];
  await workspace.ann.issues(...all.map((title) => ({ title })));
  const order = async () => (await titles(page)).map((title) => title.slice(-1)).join("");
  const stored = async () => {
    const { items } = await workspace.ann.get("issues?sort=rank");
    return items.map((issue: { title: string }) => issue.title.slice(-1)).join("");
  };
  await open(page, "issues?group=none&sort=rank");
  await expect.poll(order).toBe("1234");
  const line = async (title: string) => (await row(page, title).boundingBox())!;
  const [from, to] = [await line("Order 4"), await line("Order 2")];
  await page.mouse.move(from.x + 500, from.y + 15);
  await page.mouse.down();
  await page.mouse.move(to.x + 500, to.y + 4, { steps: 8 });
  await expect(page.locator(".line-of-drop")).toBeVisible();
  await page.mouse.up();
  await expect.poll(order).toBe("1423");
  await page.keyboard.press("Control+Shift+ArrowDown");
  await expect.poll(order).toBe("1243");
  await expect.poll(stored).toBe("1243");
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");
  await expect.poll(order).toBe("1234");
  await expect.poll(stored).toBe("1234");
});

test("Undo brings trashed issues back, and is gone after a later change", async ({ page, workspace }) => {
  await workspace.ann.issues({ title: "Keep" }, { title: "Wipe 1" }, { title: "Wipe 2" });
  await open(page, plain);
  await moveTo(page, "Wipe 1");
  await page.keyboard.press("Shift+J");
  await page.keyboard.press("Control+Backspace");
  await expect(page.getByText("Moved 2 issues to trash.")).toBeVisible();
  await expect(page.locator(".issue")).toHaveCount(1);
  await expect.poll(() => workspace.ann.titles("trashed:yes")).toEqual(["Wipe 1", "Wipe 2"]);
  const undo = page.getByRole("button", { name: "Undo" });
  await undo.click();
  await expect(page.locator(".issue")).toHaveCount(3);
  await expect(undo).toHaveCount(0);

  await page.keyboard.press("Control+Backspace");
  await expect(undo).toBeVisible();
  // The button would take back this change and not the trash.
  await pick(page, "p", "low");
  await expect(undo).toHaveCount(0);
});

test("a project shows what is done of it, and leads to its issues", async ({ page, workspace }) => {
  await workspace.ann.post("projects", { name: "Goal, 2", teams: ["ENG"], status: "started" });
  await workspace.ann.issues(
    { title: "Aim", project: "Goal, 2", status: "Todo" },
    { title: "Hit", project: "Goal, 2", status: "Done" },
    { title: "Elsewhere" },
  );
  await open(page);
  await sidebar(page).getByRole("link", { name: "Goal, 2" }).click();
  await expect(page.getByRole("heading", { name: "Goal, 2" })).toBeVisible();
  await expect(page.locator("header .done")).toHaveText("1/2");
  await page.getByRole("button", { name: "Add to favorites" }).click();
  await expect(sidebar(page).getByRole("link", { name: "Goal, 2" })).toHaveCount(2);
  await page.getByRole("link", { name: "All 2" }).click();
  await expect(page.locator(".issue")).toHaveCount(2);
});

test("a selection goes into the cycle of its team, which has a tab, and one key takes it out", async ({
  page,
  workspace,
}) => {
  await workspace.ann.patch("teams/ENG", { cycles: { weeks: 2, startsOn: "2026-01-05", timeZone: "UTC" } });
  await workspace.ann.issues({ title: "In 1" }, { title: "In 2" }, { title: "Out" });
  await open(page, `${plain}&filter=team:ENG`);
  await moveTo(page, "In 1");
  await page.keyboard.press("Shift+J");
  await pick(page, "Shift+C", "active");
  await expect(page.getByText("Changed 2 issues.")).toBeVisible();
  await page.getByRole("link", { name: "This cycle" }).click();
  await expect.poll(() => titles(page)).toEqual(["In 1", "In 2"]);
  await expect(count(page)).toHaveText("2");
  await expect.poll(() => workspace.ann.titles("cycle:active")).toEqual(["In 1", "In 2"]);
  await page.keyboard.press("Control+z");
  await expect.poll(() => workspace.ann.titles("cycle:active")).toEqual([]);
});

test("a favorite shows in the person's other tab at once, and in nobody else's", async ({
  page,
  context,
  workspace,
}) => {
  const key = await workspace.ann.issue("At hand");
  const cleo = await workspace.join("cleo", "Cleo Marsh");
  await open(cleo, plain);
  // Keep the second tab unfocused to verify background sync.
  const other = await context.newPage();
  await open(other, plain);
  await page.bringToFront();
  await open(page, plain);
  await moveTo(page, "At hand");
  const line = (tab: Page) => sidebar(tab).getByRole("link", { name: key });
  await page.keyboard.press("Shift+f");
  await expect(line(page)).toBeVisible();
  await expect(line(other)).toBeVisible();
  // Sync barrier: once Cleo sees the title edit, the earlier favorite event has already passed.
  await expect.poll(async () => (await workspace.ann.get("favorites")).items).toHaveLength(1);
  await workspace.ann.edit(key, { title: "Kept at hand by Ann" });
  await expect(row(cleo, "Kept at hand by Ann")).toBeVisible();
  await expect(line(cleo)).toHaveCount(0);
  await page.reload();
  await expect(line(page)).toBeVisible();

  await moveTo(page, "Kept at hand by Ann");
  await page.keyboard.press("Shift+f");
  await expect(line(page)).toHaveCount(0);
  await expect(line(other)).toHaveCount(0);
});

test.describe("on a board", () => {
  const column = (page: Page, name: string) => page.getByRole("region", { name });

  test("a card that the pointer moves changes the status for everyone", async ({ page, context, workspace }) => {
    const [key] = await workspace.ann.issues(
      { title: "Dragged", status: "Todo" },
      { title: "Going", status: "In Progress" },
    );
    const other = await context.newPage();
    await open(other, plain);
    await open(page, "issues?layout=board");
    const from = (await column(page, "Todo").locator(".card").boundingBox())!;
    const to = (await column(page, "In Progress").boundingBox())!;
    await page.mouse.move(from.x + 40, from.y + 40);
    await page.mouse.down();
    await page.mouse.move(to.x + 60, to.y + 200, { steps: 8 });
    await expect(page.locator(".held")).toBeVisible();
    await page.mouse.up();
    await expect(column(page, "In Progress").locator(".card.current")).toContainText("Dragged");
    await expect(status(other, "Dragged")).toHaveAttribute("title", "In Progress");
    await expect.poll(() => statusOf(workspace, key)).toBe("In Progress");
    await page.keyboard.press("Control+z");
    await expect.poll(() => statusOf(workspace, key)).toBe("Todo");
  });

  test("a card moves with the keys", async ({ page, workspace }) => {
    const [, key] = await workspace.ann.issues(
      { title: "Going", status: "In Progress" },
      { title: "Pushed", status: "Todo" },
    );
    await open(page, "issues?layout=board");
    await page.keyboard.press("ArrowRight");
    await expect(column(page, "Todo").locator(".card.current")).toContainText("Pushed");
    await page.keyboard.press("Shift+ArrowRight");
    await expect(column(page, "In Progress").locator(".card.current")).toContainText("Pushed");
    await expect.poll(() => statusOf(workspace, key)).toBe("In Progress");
    await page.keyboard.press("Shift+ArrowLeft");
    await expect(column(page, "Todo").locator(".card.current")).toContainText("Pushed");
    await expect.poll(() => statusOf(workspace, key)).toBe("Todo");
  });
});

test.describe("in the trash", () => {
  const item = (page: Page, title: string) => page.locator(".item", { hasText: title });

  test("a person restores an issue", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("Thrown away");
    await workspace.ann.delete(`issues/${key}`);
    await page.goto("trash");
    await item(page, "Thrown away").getByRole("button", { name: "Restore" }).click();
    await expect(page.getByText("Trash is empty.")).toBeVisible();
    expect(await workspace.ann.titles("trashed:yes")).toEqual([]);
  });

  test("a person reaches the issues past the first page", async ({ page, workspace }) => {
    const all = Array.from({ length: 51 }, (_, n) => ({ title: `Old ${n}` }));
    const keys = [
      ...(await workspace.ann.issues(...all.slice(0, 50))),
      ...(await workspace.ann.issues(...all.slice(50))),
    ];
    // The one that was changed first is the last of the list.
    for (const key of keys) await workspace.ann.delete(`issues/${key}`);
    await page.goto("trash");
    await expect(page.locator(".item")).toHaveCount(50);
    await expect(page.locator(".title", { hasText: /^Old 0$/ })).toHaveCount(0);
    await page.getByRole("button", { name: "Load more" }).click();
    await expect(page.locator(".title", { hasText: /^Old 0$/ })).toBeVisible();
    await expect(page.locator(".item")).toHaveCount(51);
    await expect(page.getByRole("button", { name: "Load more" })).toHaveCount(0);
  });
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 375, height: 700 }, hasTouch: true });

  test("a person changes a status and finds a list", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("In the pocket", { status: "Todo" });
    await open(page, plain);
    await expect(sidebar(page)).toBeHidden();
    await status(page, "In the pocket").tap();
    await page.locator(".picker li", { hasText: "In Progress" }).tap();
    await expect(status(page, "In the pocket")).toHaveAttribute("title", "In Progress");
    await expect.poll(() => statusOf(workspace, key)).toBe("In Progress");
    await page.getByRole("button", { name: "Menu" }).tap();
    await sidebar(page).getByRole("link", { name: "Engineering" }).tap();
    await expect(sidebar(page)).toBeHidden();
    await expect(page.getByRole("heading", { name: "Engineering" })).toBeVisible();
  });

  test("no page is wider than the screen", async ({ page, workspace }) => {
    const description = "- [ ] " + "a long line of words ".repeat(12) + "\n\n`" + "x".repeat(90) + "`";
    const key = await workspace.ann.issue(`${"Wide ".repeat(30)}title`, { description });
    await workspace.agent.comment(key, `@ann ${"y".repeat(120)}`);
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
      await page.goto(path);
      await expect(page.getByRole("main")).not.toContainText("Loading");
      await expect(page.getByRole("button", { name: "Menu" })).toBeVisible();
      const over = await page.evaluate(() =>
        [document.documentElement, document.querySelector("main")!].map((box) => box.scrollWidth - box.clientWidth),
      );
      expect(over, path).toEqual([0, 0]);
    }
    await page.goto("settings");
    const last = (await page.locator("header nav a").last().boundingBox())!;
    expect(last.x + last.width).toBeLessThanOrEqual(375);
  });
});
