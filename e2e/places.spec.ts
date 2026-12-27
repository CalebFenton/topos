import { type Page, expect } from "@playwright/test";
import { moveTo, topos } from "./page";
import { test } from "./sign-in";

/** The title, with or without the count of what waits in front of it. */
const title = (page: Page, name: string) => expect(page).toHaveTitle(new RegExp(`^(\\(\\d+\\) )?${name} · Topos$`));
const palette = (page: Page) => page.getByRole("dialog", { name: /^Search/ });
const text = (page: Page) => page.getByRole("textbox", { name: "Description" });
const drawn = (page: Page) => page.locator(".description .markdown");

async function start(page: Page) {
  await page.goto("/e2e/inbox");
  await title(page, "Inbox");
}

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

async function find(page: Page, words: string, first = words) {
  await page.keyboard.press("Control+k");
  await page.keyboard.type(words);
  await expect(palette(page).getByRole("option").first()).toContainText(first);
  await page.keyboard.press("Enter");
  await expect(palette(page)).toHaveCount(0);
}

async function project(name: string, description: string) {
  await topos(
    "project",
    "create",
    name,
    "--team",
    "ENG",
    "--status",
    "started",
    "--lead",
    "ann",
    "--description",
    description,
  );
  await topos("milestone", "create", name, "First users", "--target", "2027-02-01");
  await topos("milestone", "create", name, "Everyone");
  const titles = { Todo: "Next step", Backlog: "Some day", Done: "Over" };
  for (const [status, title] of Object.entries(titles)) {
    await topos(
      "issue",
      "create",
      `${name}: ${title}`,
      "--team",
      "ENG",
      "--status",
      status,
      "--project",
      name,
      "--milestone",
      "First users",
    );
  }
}

test("Topos opens at what waits, and two keys lead to every other place", async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveURL(/\/e2e\/inbox$/);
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

  await find(page, "engin", "Engineering");
  await title(page, "Engineering");
  await press(page, "g b");
  await expect(page).toHaveURL(/filter=team:ENG%20category:backlog$/);
  await press(page, "g e");
  await expect(page).toHaveURL(/filter=team:ENG$/);

  await moveTo(page, 1);
  await press(page, "s");
  await expect(page.getByRole("dialog", { name: "Change status" })).toBeVisible();
  await page.keyboard.press("Escape");
  await press(page, "f");
  await page.keyboard.type("g i");
  await expect(page).not.toHaveURL(/inbox/);
});

test("the palette finds a view, a project and a page of the settings", async ({ page }) => {
  await topos("call", "create_view", "name=Burning", "filter=priority:urgent");
  await topos("project", "create", "Quiet hours", "--team", "ENG");
  await start(page);
  await expect(page.locator("#sidebar").getByRole("link", { name: "Burning" })).toBeVisible();
  await find(page, "burn", "Burning");
  await title(page, "Burning");
  await find(page, "quiet", "Quiet hours");
  await title(page, "Quiet hours");
  await expect(page.locator(".description")).toContainText("Add description");
  await find(page, "peop", "People");
  await expect(page).toHaveURL(/\/settings\/people$/);
  await find(page, "agent act", "Agent activity");
  await title(page, "Agent activity");
  await topos("view", "delete", "Burning", "--yes");
});

test("the words that people use find a command first, and Enter runs it", async ({ page }) => {
  await start(page);
  await find(page, "create an issue", "Create issue");
  await expect(page.getByRole("dialog", { name: "New issue" })).toBeVisible();
  await page.keyboard.press("Escape");
  await find(page, "keyboard", "Keyboard shortcuts");
  await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toBeVisible();
});

test("a person reads the text of a project and changes it, without a mouse", async ({ page }) => {
  const name = `Launch ${Date.now()}`;
  await project(name, "# Why\n\nPeople wait **too long**.");
  await start(page);
  await press(page, "g p");
  await expect(page.getByRole("link", { name })).toHaveCount(2);
  const line = page.getByRole("main").getByRole("link", { name });
  await expect(async () => {
    await page.keyboard.press("j");
    await expect(line).toBeFocused({ timeout: 50 });
  }).toPass();
  await page.keyboard.press("Enter");
  await title(page, name);
  await expect(drawn(page)).toContainText("People wait too long.");
  for (const stage of ["Active 1", "Backlog 1", "All 3"]) {
    await expect(page.getByRole("link", { name: stage, exact: true })).toBeVisible();
  }
  await expect(page.locator(".fields")).toContainText("Ann Okafor");

  await page.keyboard.press("e");
  await expect(text(page)).toBeFocused();
  await page.keyboard.press("Control+a");
  await page.keyboard.type("Nobody waits.");
  await page.keyboard.press("Control+Enter");
  await expect(drawn(page)).toHaveText("Nobody waits.");
  expect(await topos("project", "view", name)).toContain("Nobody waits.");
  await expect(page.locator(".description .by")).toContainText("Ann Okafor");

  await page.keyboard.press("e");
  await page.keyboard.press("Control+a");
  await page.keyboard.type("Mine.");
  await topos("project", "edit", name, "--description", "The agent's.", "--description-version", "2");
  await expect(page.locator(".conflict")).toContainText("The agent's.");
  await page.getByRole("button", { name: "Keep saved text" }).press("Enter");
  await expect(drawn(page)).toHaveText("The agent's.");
  await page.getByRole("button", { name: "Version history" }).press("Enter");
  await expect(page.locator(".versions > li")).toHaveCount(2);
  await page.getByRole("button", { name: "Version 1" }).press("Enter");
  await expect(page.locator(".versions .markdown")).toContainText("People wait too long.");

  await topos("project", "edit", name, "--description", "Final.", "--description-version", "3");
  await expect(drawn(page).first()).toHaveText("Final.");
});

test("the keys lead from a project to its issues and back", async ({ page }) => {
  const name = `Move ${Date.now()}`;
  await project(name, "The plan.");
  await start(page);
  await expect(page.locator("#sidebar").getByRole("link", { name })).toBeVisible();
  await find(page, name);
  await expect(page.locator(".description")).toContainText("The plan.");
  await press(page, "g e");
  await expect(page.locator(".issue")).toHaveCount(3);
  await press(page, "g b");
  await expect(page.locator(".issue")).toHaveCount(1);
  await page.keyboard.press("j");
  await expect(page.locator(".issue.current")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(page.locator("h1")).toHaveText(`${name}: Some day`);
  await press(page, "g o");
  await expect(page.locator(".description")).toContainText("The plan.");
  await page.keyboard.press("j");
  await page.keyboard.press("Enter");
  await expect(page.locator(".issue")).toHaveCount(3);
  await press(page, "g o");
  await expect(page.locator(".description")).toContainText("The plan.");
  await page.keyboard.press("Escape");
  await title(page, "Projects");
});

test("what an agent filed waits in a list until a person has read it", async ({ page }) => {
  const person = process.env.TOPOS_TOKEN;
  process.env.TOPOS_TOKEN = process.env.TOPOS_AGENT_TOKEN;
  const name = `Filed ${Date.now()}`;
  await topos("issue", "create", name, "--team", "ENG", "--description", "I believe it is the cache.", "--new");
  process.env.TOPOS_TOKEN = person;
  await start(page);
  await press(page, "g r");
  const filed = page.locator(".issue", { hasText: name });
  await expect(filed).toBeVisible();
  await page.keyboard.press("Control+k");
  await page.keyboard.type(name);
  await expect(palette(page).getByRole("option").first()).toContainText(name);
  await page.keyboard.press("Enter");
  await expect(page.locator(".read-by")).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(page.locator(".read-by")).toContainText("Read by you");
  await page.keyboard.press("Escape");
  await title(page, "Agent activity");
  await expect(filed).toHaveCount(0);
});

test("what waits on a person is in their list, in the backlog too", async ({ page }) => {
  const name = `For Ann ${Date.now()}`;
  await topos("issue", "create", name, "--team", "ENG", "--status", "Backlog", "--assignee", "ann", "--new");
  await start(page);
  await press(page, "g m");
  await expect(page.locator(".issue", { hasText: name })).toBeVisible();
});

test("the projects are not said to be none before they are there", async ({ page }) => {
  let go = () => {};
  const held = new Promise<void>((free) => (go = free));
  await page.route("**/sync/rows*", async (route) => {
    await held;
    await route.continue();
  });
  await page.goto("/e2e/projects");
  await expect(page.getByRole("main")).toHaveText("Loading…");
  go();
  await expect(page.getByRole("main")).not.toHaveText("Loading…");
});
