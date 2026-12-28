import { expect } from "@playwright/test";
import {
  active,
  current,
  description,
  drawn,
  fault,
  field,
  find,
  heading,
  moveTo,
  newComment,
  open,
  openIssue,
  palette,
  pick,
  plain,
} from "./page";
import { test } from "./workspace";

const cycles = { weeks: 2, startsOn: "2026-01-05", timeZone: "UTC" };

test("a person files, edits, comments on and closes an issue without a mouse", async ({ page, workspace }) => {
  await workspace.ann.issue("Here before", { status: "Todo" });
  await open(page, active);
  await page.keyboard.press("c");
  await page.keyboard.type("Filed from the keyboard");
  await page.keyboard.press("Tab");
  await page.keyboard.type("The *first* text.");
  await page.keyboard.press("Control+Enter");
  const created = page.locator(".message a");
  await expect(created).toBeFocused();
  const key = await created.innerText();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`/issue/${key}$`));
  await expect(drawn(page).locator("em")).toHaveText("first");

  await page.keyboard.press("r");
  await page.keyboard.press("End");
  await page.keyboard.type(", then renamed");
  await page.keyboard.press("Enter");
  await expect(heading(page)).toHaveText("Filed from the keyboard, then renamed");

  await page.keyboard.press("e");
  await expect(description(page)).toBeFocused();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("\n\nAnd a **second** one.");
  await page.keyboard.press("Control+Enter");
  await expect(drawn(page).locator("strong")).toHaveText("second");

  await page.keyboard.press("m");
  await page.keyboard.type("It works on `Safari` too.");
  await expect(page.getByRole("button", { name: "Comment", exact: true })).toBeInViewport({ ratio: 1 });
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".comment code")).toHaveText("Safari");
  await expect(newComment(page)).toHaveValue("");

  await pick(page, "s", "done");
  await expect(field(page, "status")).toHaveText("Done");
  await expect(page.locator(".trail")).toContainText("changed status from Backlog to Done");
  await expect(page.locator(".trail .who").first()).toContainText("Ann Okafor");

  await expect(page.locator(".save-state")).toHaveText("Saved");
  expect(await workspace.ann.read(key)).toMatchObject({
    title: "Filed from the keyboard, then renamed",
    description: "The *first* text.\n\nAnd a **second** one.",
    status: "Done",
  });
  const { items } = await workspace.ann.get(`issues/${key}/comments`);
  expect(items).toMatchObject([{ body: "It works on `Safari` too." }]);
});

test("Enter opens the current issue, and Escape returns to its row", async ({ page, workspace }) => {
  await workspace.ann.issues({ title: "One" }, { title: "Two" }, { title: "Three" });
  await open(page, plain);
  await moveTo(page, "Two");
  await page.keyboard.press("Enter");
  await expect(heading(page)).toHaveText("Two");
  await page.keyboard.press("j");
  await expect(heading(page)).toHaveText("Three");
  await page.keyboard.press("k");
  await expect(heading(page)).toHaveText("Two");
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/issues\?group=none&sort=created$/);
  await expect(current(page)).toContainText("Two");
});

test("a picker that closes gives the focus back to the button that opened it", async ({ page, workspace }) => {
  await openIssue(page, await workspace.ann.issue("Focused"));
  const button = field(page, "priority");
  await button.focus();
  await page.keyboard.press("Enter");
  const picker = page.getByRole("dialog", { name: "Change priority" });
  await expect(picker).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(picker).toHaveCount(0);
  await expect(button).toBeFocused();
  await pick(page, "Enter", "urgent");
  await expect(button).toHaveText("Urgent");
  await expect(button).toBeFocused();
});

test("a person sets an estimate and a due date by typing them", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("Sized");
  await openIssue(page, key);
  await pick(page, "Shift+E", "5");
  await expect(page.locator(".trail")).toContainText("set estimate to 5");
  // Escape gives up what is typed.
  await page.keyboard.press("Shift+E");
  await page.keyboard.type("7");
  await page.keyboard.press("Escape");
  await expect(field(page, "estimate")).toHaveText(/^5\b/);
  await pick(page, "Shift+D", "2030-12-31");
  await expect(field(page, "due-date")).toHaveText("31 Dec 2030");
  await expect.poll(() => workspace.ann.read(key)).toMatchObject({ estimate: 5, dueDate: "2030-12-31" });
});

test("a person puts an issue into a project, a milestone and a cycle", async ({ page, workspace }) => {
  await workspace.ann.post("projects", { name: "Faster search", teams: ["ENG"] });
  await workspace.ann.post("projects/Faster search/milestones", { name: "Beta" });
  await workspace.ann.patch("teams/ENG", { cycles });
  const key = await workspace.ann.issue("Part of a plan");
  await openIssue(page, key);
  await page.keyboard.press("Shift+M");
  await expect(page.locator("dialog")).toContainText("No options.");
  await page.keyboard.press("Escape");
  await pick(page, "Shift+P", "faster");
  await expect(field(page, "project")).toHaveText("Faster search");
  await pick(page, "Shift+M", "beta");
  await expect(field(page, "milestone")).toHaveText("Beta");
  await pick(page, "Shift+C", "active");
  await expect(field(page, "cycle")).toHaveText("Cycle 1");
  await expect(page.locator(".trail")).toContainText("set project to Faster search");
  await expect(page.locator(".refusals")).toBeEmpty();
});

test("a sub-issue takes the words of a draft and the project of its parent", async ({ page, workspace }) => {
  await workspace.ann.post("projects", { name: "Faster search", teams: ["ENG"] });
  const key = await workspace.ann.issue("The parent", { project: "Faster search" });
  await openIssue(page, key);
  await page.keyboard.press("c");
  await page.keyboard.type("Left over");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Sub-issue" }).click();
  const dialog = page.getByRole("dialog", { name: "New issue" });
  await expect(dialog.getByRole("textbox", { name: "Title" })).toHaveValue("Left over");
  await expect(dialog).toContainText(`Sub-issue of ${key}`);
  await expect(dialog.getByRole("button", { name: "Project: Faster search" })).toBeVisible();
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".sub-issues")).toContainText("Left over");
  expect(await workspace.ann.titles(`parent:${key} project:"Faster search"`)).toEqual(["Left over"]);
});

test("an issue in the trash says so at its address, and comes back from there", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("Thrown away", { description: "Its text." });
  await openIssue(page, key);
  await page.keyboard.press("Control+Backspace");
  await expect(page.getByText(`Moved ${key} to trash.`)).toBeVisible();
  await expect.poll(() => workspace.ann.titles("trashed:yes")).toEqual(["Thrown away"]);
  await page.goBack();
  await expect(page.locator("main")).toContainText(`${key} is in trash`);
  await expect(page.getByRole("button", { name: "Restore" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(drawn(page)).toHaveText("Its text.");
});

test("an issue that moves to another team has another address", async ({ page, workspace }) => {
  await workspace.ann.post("teams", { key: "OPS", name: "Operations" });
  await openIssue(page, await workspace.ann.issue("It moves"));
  await page.keyboard.press("Control+k");
  await page.keyboard.type("another team");
  await page.keyboard.press("Enter");
  await page.keyboard.type("oper");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/issue\/OPS-1$/);
  await expect(heading(page)).toHaveText("It moves");
});

test("a create whose answer is lost makes one issue", async ({ page, workspace }) => {
  await workspace.ann.issue("Here before");
  await open(page);
  let sent = 0;
  await page.route("**/api/v1/issues", async (route) => {
    // Playwright's route.fetch() omits Sec-Fetch-Site, which the server's CSRF check requires.
    const headers = { ...route.request().headers(), "sec-fetch-site": "same-origin" };
    const answer = await route.fetch({ headers });
    sent += 1;
    await (sent === 1 ? route.abort() : route.fulfill({ response: answer }));
  });
  await page.keyboard.press("c");
  await page.keyboard.type("Only once");
  await page.keyboard.press("Control+Enter");
  // The person sends it again, and the page does not do so by itself.
  await expect(page.getByRole("dialog").getByRole("alert")).toContainText("Could not create issue");
  expect(sent).toBe(1);
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".message a")).toBeVisible();
  expect(sent).toBe(2);
  expect(await workspace.ann.titles('"Only once"')).toEqual(["Only once"]);
});

test("the palette finds an issue and runs a command on it", async ({ page, workspace }) => {
  const [parent, key] = await workspace.ann.issues({ title: "The haystack" }, { title: "A needle in the hay" });
  await open(page);
  await find(page, "needle hay", key);
  await expect(page.locator("header .key")).toHaveText(key);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("set parent");
  await page.keyboard.press("Enter");
  await page.keyboard.type(parent);
  await expect(page.getByRole("option").first()).toContainText("The haystack");
  await page.keyboard.press("Enter");
  await expect(page.locator(".parent a")).toContainText(parent);
  await page.locator(".parent a").click();
  await expect(page.locator(".sub-issues")).toContainText("A needle in the hay");
});

test("the palette finds an issue by its texts, below what is found by title", async ({ page, workspace }) => {
  const described = await workspace.ann.issue("One thing", { description: "The zeppelin loses gas over the sea." });
  const discussed = await workspace.ann.issue("Another thing");
  await workspace.ann.comment(discussed, "The tachometer reads zero.");
  await open(page);
  const found = (key: string) => page.getByRole("option").filter({ hasText: key });
  await page.keyboard.press("Control+k");
  const words = palette(page).getByRole("combobox");
  await words.fill("zeppelin");
  await expect(found(described)).toContainText("loses gas over the sea");
  await words.fill("tachometer");
  await expect(found(discussed)).toContainText("Comment: The tachometer reads zero.");
  await words.fill("another thing");
  await expect(page.getByRole("option").first()).toContainText(discussed);
});

test("the palette says when only this browser searches", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("One thing");
  await open(page);
  await page.route("**/api/v1/search?*", (route) => route.abort());
  await page.keyboard.press("Control+k");
  await page.keyboard.type("one thing");
  await expect(page.getByRole("option").first()).toContainText(key);
  await expect(palette(page)).toContainText("searching local titles and keys only");
});

test("an address that names no issue says so", async ({ page }) => {
  await page.goto("issue/ENG-9999");
  await expect(page.locator("main")).toContainText("ENG-9999 not found");
  await page.goto("/other/issue/ENG-1");
  await expect(page.locator("main")).toContainText("Access denied");
});

test("an issue that the server fails to read says so, and is not said to be missing", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("Not readable", { description: "A text." });
  await page.route("**/api/v1/issues/**", fault);
  await page.goto(`issue/${key}`);
  await expect(page.locator(".description .failure")).toContainText("It broke.");
  await expect(page.locator(".description")).not.toContainText("Loading");
  await page.goto("issue/ENG-9999");
  await expect(page.locator("main")).toContainText("Could not load ENG-9999");
});

test("a person reads, comments and changes a status on a phone", async ({ page, workspace }) => {
  const table = "| a | b |\n|---|---|\n| 1 | " + "wide".repeat(60) + " |";
  const code = "```\n" + "long ".repeat(60) + "\n```";
  const title = "A title that is long enough to need more than one line on a phone";
  const key = await workspace.ann.issue(title, { description: `Text.\n\n${table}\n\n${code}` });
  await page.setViewportSize({ width: 375, height: 667 });
  await open(page, plain);
  await page.getByText(title).click();
  await expect(drawn(page)).toContainText("Text.");
  await expect(page.locator("header .key")).toHaveText(key);
  const wide = await page.evaluate(() => {
    const box = document.querySelector(".reading")!;
    return [document.documentElement.scrollWidth, box.scrollWidth - box.clientWidth];
  });
  expect(wide).toEqual([375, 0]);
  await field(page, "status").click();
  await page.getByRole("option", { name: "In Progress" }).click();
  await expect(field(page, "status")).toHaveText("In Progress");
  await newComment(page).fill("Written on a phone");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(page.locator(".comment")).toContainText("Written on a phone");
});
