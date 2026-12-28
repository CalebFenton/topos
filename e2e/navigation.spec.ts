import { type Page, expect } from "@playwright/test";
import { current, description, drawn, find, heading, open, palette, sidebar } from "./page";
import { type Workspace, test } from "./workspace";

/** The title, with or without the count of unread notifications in front of it. */
const title = (page: Page, name: string) => expect(page).toHaveTitle(new RegExp(`^(\\(\\d+\\) )?${name} · Topos$`));

/**
 * Dispatches a single key or a two-key chord (such as `g i`) in one turn so a
 * busy host cannot exceed the 2 s chord window between presses.
 */
async function press(page: Page, keys: string) {
  const pair = keys.split(" ");
  if (pair.length === 1) return page.keyboard.press(keys);
  await page.evaluate((pair) => {
    for (const key of pair) {
      const init = { key, code: `Key${key.toUpperCase()}`, bubbles: true, cancelable: true };
      (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", init));
    }
  }, pair);
}

/** The page takes keys from the moment that it has a title. */
async function start(page: Page) {
  await page.goto("inbox");
  await title(page, "Inbox");
}

/** The project Launch, with an issue to do, one in the backlog and one that is done. */
async function launch({ ann }: Workspace, description = "The plan.") {
  await ann.post("projects", { name: "Launch", teams: ["ENG"], status: "started", lead: "ann", description });
  await ann.issues(
    { title: "Next step", project: "Launch", status: "Todo" },
    { title: "Some day", project: "Launch", status: "Backlog" },
    { title: "Over", project: "Launch", status: "Done" },
  );
}

test("Topos opens at the inbox, and two keys lead to every other place", async ({ page, workspace }) => {
  await workspace.ann.issue("Here before");
  await page.goto("/");
  await expect(page).toHaveURL(/\/inbox$/);
  await title(page, "Inbox");
  for (const [keys, name, address] of [
    ["g m", "My issues", /filter=assignee:me$/],
    ["g r", "Agent activity", /filter=by:agent%20read:no$/],
    ["g p", "Projects", /\/projects$/],
    ["g x", "Trash", /\/trash$/],
    ["g s", "Settings", /\/settings$/],
    ["g b", "All issues", /filter=category:backlog$/],
    ["g e", "All issues", /\/issues\??$/],
    ["g t", "All issues", /filter=category:started,unstarted$/],
    ["g i", "Inbox", /\/inbox$/],
  ] as const) {
    await press(page, keys);
    await expect(page, keys).toHaveURL(address);
    await title(page, name);
  }
});

test("the keys for a stage stay in the list of a team, and a box keeps its keys", async ({ page, workspace }) => {
  await workspace.ann.issue("Here before");
  await start(page);
  await find(page, "engin", "Engineering");
  await title(page, "Engineering");
  await press(page, "g b");
  await expect(page).toHaveURL(/filter=team:ENG%20category:backlog$/);
  await press(page, "g e");
  await expect(page).toHaveURL(/filter=team:ENG$/);
  await press(page, "f");
  await page.keyboard.type("g i");
  await expect(page).not.toHaveURL(/inbox/);
});

test("the palette finds a view, a project and a page of the settings", async ({ page, workspace }) => {
  await workspace.ann.post("views", { name: "Burning", filter: "priority:urgent" });
  await workspace.ann.post("projects", { name: "Quiet hours", teams: ["ENG"] });
  await start(page);
  await expect(sidebar(page).getByRole("link", { name: "Burning" })).toBeVisible();
  await find(page, "burn", "Burning");
  await title(page, "Burning");
  await find(page, "quiet", "Quiet hours");
  await title(page, "Quiet hours");
  await expect(page.locator(".description")).toContainText("Add description");
  await find(page, "peop", "People");
  await expect(page).toHaveURL(/\/settings\/people$/);
});

test.describe("a project", () => {
  test("opens from the list of projects, without a mouse", async ({ page, workspace }) => {
    await launch(workspace, "# Why\n\nPeople wait **too long**.");
    await page.goto("projects");
    const line = page.getByRole("main").getByRole("link", { name: "Launch" });
    await expect(line).toBeVisible();
    await page.keyboard.press("j");
    await expect(line).toBeFocused();
    await page.keyboard.press("Enter");
    await title(page, "Launch");
    await expect(drawn(page)).toContainText("People wait too long.");
    for (const stage of ["Active 1", "Backlog 1", "All 3"]) {
      await expect(page.getByRole("link", { name: stage, exact: true })).toBeVisible();
    }
    await expect(page.locator(".fields")).toContainText("Ann Okafor");
  });

  test("has a text that saves itself, says who wrote it and keeps its versions", async ({ page, workspace }) => {
    await launch(workspace);
    await page.goto("projects");
    await page.getByRole("main").getByRole("link", { name: "Launch" }).click();
    await expect(drawn(page)).toHaveText("The plan.");
    await page.keyboard.press("e");
    await expect(description(page)).toBeFocused();
    await page.keyboard.press("Control+a");
    await page.keyboard.type("Nobody waits.");
    await page.keyboard.press("Control+Enter");
    await expect(drawn(page)).toHaveText("Nobody waits.");
    await expect(page.locator(".description .by")).toContainText("Ann Okafor");
    await expect.poll(() => workspace.ann.get("projects/Launch")).toMatchObject({ description: "Nobody waits." });

    await workspace.agent.patch("projects/Launch", { description: "The agent's.", descriptionVersion: 2 });
    await expect(drawn(page)).toHaveText("The agent's.");
    await page.getByRole("button", { name: "Version history" }).press("Enter");
    await expect(page.locator(".versions > li")).toHaveCount(2);
    await page.getByRole("button", { name: "Version 1" }).press("Enter");
    await expect(page.locator(".versions .markdown")).toHaveText("The plan.");
  });

  test("leads to its issues and back by the keys", async ({ page, workspace }) => {
    await launch(workspace);
    await start(page);
    await expect(sidebar(page).getByRole("link", { name: "Launch" })).toBeVisible();
    await find(page, "Launch");
    await expect(page.locator(".description")).toContainText("The plan.");
    await press(page, "g e");
    await expect(page.locator(".issue")).toHaveCount(3);
    await press(page, "g b");
    await expect(page.locator(".issue")).toHaveCount(1);
    await page.keyboard.press("j");
    await expect(current(page)).toHaveCount(1);
    await page.keyboard.press("Enter");
    await expect(heading(page)).toHaveText("Some day");
    await press(page, "g o");
    await expect(page.locator(".description")).toContainText("The plan.");
    await page.keyboard.press("Escape");
    await title(page, "Projects");
  });
});

test("a person changes the name, the date and the teams of a project in place", async ({ page, workspace }) => {
  await workspace.ann.post("teams", { key: "OPS", name: "Operations" });
  await workspace.ann.post("teams", { key: "WEB", name: "Website" });
  const { id } = await workspace.ann.post("projects", { name: "Launch", teams: ["ENG"] });
  await page.goto(`project/${id}`);
  const name = page.getByRole("textbox", { name: "Project name" });
  await name.fill("Lift-off");
  await name.press("Enter");
  await expect(page.locator("header h1")).toHaveText("Lift-off");

  await page.getByRole("button", { name: /^Target: / }).click();
  await page.keyboard.type("2030-12-31");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Target: 31 Dec 2030" })).toBeVisible();

  // The picker stays open for several teams.
  await page.getByRole("button", { name: "Teams: ENG" }).click();
  await page.getByRole("option", { name: "Operations" }).click();
  await page.getByRole("option", { name: "Website" }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: /^Teams: / })).toContainText("WEB");
  await expect
    .poll(() => workspace.ann.get(`projects/${id}`))
    .toMatchObject({
      name: "Lift-off",
      targetDate: "2030-12-31",
      teams: ["ENG", "OPS", "WEB"],
    });
});

test("what an agent filed is in a list until a person has read it", async ({ page, workspace }) => {
  await workspace.agent.issue("Filed by an agent", { description: "I believe it is the cache." });
  await open(page, "issues?filter=by:agent%20read:no");
  await title(page, "Agent activity");
  await page.keyboard.press("j");
  await page.keyboard.press("Enter");
  await expect(page.locator(".read-by")).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(page.locator(".read-by")).toContainText("Read by you");
  await page.keyboard.press("Escape");
  await title(page, "Agent activity");
  await expect(page.getByText("No matching issues.")).toBeVisible();
});

test("an issue of a person is in their list, in the backlog too", async ({ page, workspace }) => {
  await workspace.ann.issue("For Ann", { status: "Backlog", assignee: "ann" });
  await start(page);
  await sidebar(page).getByRole("link", { name: "My issues" }).click();
  await expect(page.locator(".issue", { hasText: "For Ann" })).toBeVisible();
});

test("the projects are not said to be none before they are there", async ({ page }) => {
  let go = () => {};
  const held = new Promise<void>((free) => (go = free));
  await page.route("**/sync/rows*", async (route) => {
    await held;
    await route.continue();
  });
  await page.goto("projects");
  await expect(page.getByRole("main")).toHaveText("Loading…");
  go();
  await expect(page.getByRole("main")).not.toHaveText("Loading…");
});

test("the palette closes with the key that opened it", async ({ page }) => {
  await start(page);
  await page.keyboard.press("Control+k");
  await expect(palette(page)).toBeVisible();
  await page.keyboard.press("Control+k");
  await expect(palette(page)).toHaveCount(0);
});

test("a dialog keeps the keys from the page below, also without the focus", async ({ page }) => {
  await page.goto("projects");
  await page.getByRole("button", { name: "New project" }).click();
  const dialog = page.getByRole("dialog", { name: "New project" });
  await expect(dialog.getByRole("textbox", { name: "Name" })).toBeFocused();
  await page.keyboard.press("Control+k");
  await expect(palette(page)).toHaveCount(0);
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.keyboard.press("Control+k");
  await page.keyboard.press("c");
  await press(page, "g i");
  await expect(page.getByRole("dialog")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page).toHaveURL(/\/projects$/);
  await page.keyboard.press("Control+k");
  await expect(palette(page)).toBeVisible();
});

test("two teams chosen one after the other both join a project", async ({ page, workspace }) => {
  await workspace.ann.post("teams", { key: "OPS", name: "Operations" });
  await workspace.ann.post("teams", { key: "WEB", name: "Website" });
  const { id } = await workspace.ann.post("projects", { name: "Launch", teams: ["ENG"] });
  await page.goto(`project/${id}`);
  let go = () => {};
  const held = new Promise<void>((free) => (go = free));
  await page.route("**/api/v1/projects/*", async (route) => {
    if (route.request().method() === "PATCH") await held;
    await route.fallback();
  });
  for (const name of ["Operations", "Website"]) {
    await page.getByRole("button", { name: /^Teams: / }).click();
    await page.getByRole("option", { name }).click();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
  }
  go();
  await expect.poll(async () => (await workspace.ann.get(`projects/${id}`)).teams).toEqual(["ENG", "OPS", "WEB"]);
});
