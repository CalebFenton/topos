import { type Page, expect } from "@playwright/test";
import { active, agent as topos } from "./page";
import { test } from "./sign-in";

async function create(title: string, ...fields: string[]) {
  const answer = await topos("issue", "create", title, "--team", "ENG", "--new", ...fields);
  return answer.match(/ENG-\d+/)![0];
}

async function open(page: Page, path: string) {
  await page.goto(`${path}`);
}

async function openIssue(page: Page, key: string) {
  await open(page, `/e2e/issue/${key}`);
  await expect(page.locator("header .key")).toHaveText(key);
  await expect(page.locator(".description")).not.toContainText("Loading");
}

const text = (page: Page) => page.getByRole("textbox", { name: "Description" });
const newComment = (page: Page) => page.getByRole("textbox", { name: "New comment" });
const drawn = (page: Page) => page.locator(".description .markdown");
const field = (page: Page, name: string) => page.locator(`#field-${name}`);

test("a person files, edits, comments on and closes an issue without a mouse", async ({ page }) => {
  await open(page, active);
  await expect(page.locator(".issue").first()).toBeVisible();
  await page.keyboard.press("c");
  await page.keyboard.type("Filed from the keyboard");
  await page.keyboard.press("Tab");
  await page.keyboard.type("The *first* text.");
  await page.keyboard.press("Control+Enter");
  const created = page.locator(".message a");
  await expect(created).toBeFocused();
  const key = await created.innerText();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`/e2e/issue/${key}$`));
  await expect(drawn(page).locator("em")).toHaveText("first");

  await page.keyboard.press("r");
  await page.keyboard.press("End");
  await page.keyboard.type(", then renamed");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { level: 1 }).last()).toHaveText("Filed from the keyboard, then renamed");

  await page.keyboard.press("e");
  await expect(text(page)).toBeFocused();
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

  await page.keyboard.press("s");
  await page.keyboard.type("done");
  await page.keyboard.press("Enter");
  await expect(field(page, "status")).toHaveText("Done");
  await expect(page.locator(".trail")).toContainText("changed status from Backlog to Done");
  await expect(page.locator(".trail .who").first()).toContainText("Ann Okafor");

  const saved = await topos("issue", "view", key);
  expect(saved).toContain("Filed from the keyboard, then renamed");
  expect(saved).toContain("And a **second** one.");
  expect(saved).toContain("It works on `Safari` too.");
  expect(saved).toContain("Done");
});

test("Enter opens the current issue, and Escape returns to its row", async ({ page }) => {
  await open(page, "/e2e/issues?group=none&sort=created");
  await expect(page.locator(".issue").first()).toBeVisible();
  await page.keyboard.press("Home");
  await page.keyboard.press("j");
  await page.keyboard.press("j");
  const key = await page.locator(".issue.current .key").innerText();
  await page.keyboard.press("Enter");
  await expect(page.locator("header .key")).toHaveText(key);
  await page.keyboard.press("j");
  await expect(page.locator("header .key")).not.toHaveText(key);
  await page.keyboard.press("k");
  await expect(page.locator("header .key")).toHaveText(key);
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/issues\?group=none&sort=created$/);
  await expect(page.locator(".issue.current .key")).toHaveText(key);
});

test("a click in a description edits it in place, and it saves itself", async ({ page }) => {
  const key = await create("Written in place", "--description", "First.\n\nThe second paragraph.");
  await openIssue(page, key);
  const box = (await drawn(page).boundingBox())!;
  await drawn(page).getByText("The second paragraph.").click();
  await expect(text(page)).toBeFocused();
  // The words stay where they were.
  expect((await text(page).boundingBox())!.y + 6).toBeCloseTo(box.y, 0);
  await expect(page.getByRole("button", { name: /^(Save|Edit|Preview)$/ })).toHaveCount(0);
  const saved = page.locator(".save-state");
  // The caret is at the clicked paragraph.
  await page.keyboard.type("One. ");
  await expect(saved).toHaveText("Saved");
  await expect(text(page)).toBeFocused();
  await page.keyboard.type("Two. ");
  await expect(saved).toHaveText("Saving…");
  await expect(saved).toHaveText("Saved");
  await page.keyboard.press("Escape");
  await expect(drawn(page)).toContainText("One. Two. The second paragraph.");
  await page.reload();
  await expect(drawn(page)).toContainText("One. Two. The second paragraph.");
  // Both saves are one visit, so history has only the text from before it.
  await page.getByRole("button", { name: "Version history" }).click();
  await expect(page.locator(".versions > li")).toHaveCount(1);
  await expect(page.locator(".versions")).toContainText("Version 1");
});

test("a click ticks a box of a description for everyone", async ({ page, context }) => {
  const key = await create("With boxes", "--description", "- [x] Done\n- [ ] Still to do");
  const other = await context.newPage();
  await openIssue(other, key);
  await openIssue(page, key);
  const boxes = (at: Page) => drawn(at).getByRole("checkbox");
  await boxes(page).nth(1).click();
  await expect(boxes(page).nth(1)).toBeChecked();
  await expect(text(page)).toHaveCount(0);
  await expect(boxes(other).nth(1)).toBeChecked();
  await page.reload();
  await expect(boxes(page).nth(1)).toBeChecked();
  expect(await topos("issue", "view", key)).toContain("- [x] Still to do");
  await boxes(page).nth(0).click();
  await expect(boxes(other).nth(0)).not.toBeChecked();
});

test("a description saved in two tabs loses neither text", async ({ page, context }) => {
  const key = await create("Two people write", "--description", "Both start here.");
  const other = await context.newPage();
  await openIssue(page, key);
  await openIssue(other, key);
  await page.keyboard.press("e");
  await text(page).fill("Both start here.\nMine.");
  await other.keyboard.press("e");
  await text(other).fill("Both start here.\nTheirs.");
  await other.keyboard.press("Control+Enter");
  await expect(drawn(other)).toContainText("Theirs.");

  const conflict = page.locator(".conflict");
  await expect(conflict).toContainText("Ann Okafor");
  await expect(conflict.locator(".new")).toHaveText("Theirs.");
  await expect(text(page)).toHaveValue("Both start here.\nMine.");
  expect(await topos("issue", "view", key)).toContain("Theirs.");

  // The draft waits for a choice, also after a visit elsewhere.
  await page.reload();
  await expect(page.locator(".conflict")).toBeVisible();
  await expect(text(page)).toHaveValue("Both start here.\nMine.");
  await text(page).fill("Both start here.\nMine.\nTheirs.");
  await page.getByRole("button", { name: "Replace with mine" }).click();
  await expect(drawn(page)).toContainText("Mine.");
  await expect(drawn(other)).toContainText("Mine.");
  expect(await topos("issue", "view", key)).toMatch(/Mine\.\s+Theirs\./);
});

test("a save that an agent overtakes shows both texts", async ({ page }) => {
  const key = await create("An agent is faster", "--description", "Old.");
  await openIssue(page, key);
  await page.keyboard.press("e");
  await text(page).fill("Mine.");
  // Commit the agent's edit right before the page's PATCH reaches the server.
  await page.route("**/api/v1/issues/*", async (route) => {
    if (route.request().method() === "PATCH") {
      await topos("issue", "edit", key, "--description", "Theirs.", "--description-version", "1");
    }
    await route.continue();
  });
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".conflict")).toContainText("Theirs.");
  await expect(text(page)).toHaveValue("Mine.");
  await page.getByRole("button", { name: "Keep saved text" }).click();
  await expect(drawn(page)).toHaveText("Theirs.");
});

test("the trail says who wrote what, and keeps what an edit replaced", async ({ page }) => {
  const key = await create("A trail", "--description", "Text.");
  await topos("comment", "create", key, "Tried a longer timeout. It did not help.");
  await openIssue(page, key);
  const first = page.locator(".comment").first();
  await expect(first.locator(".who")).toHaveText(/claude-code\s*agent of Ann Okafor/);
  await expect(first.getByRole("img", { name: "Agent" })).toBeVisible();
  await expect(page.locator(".trail .changed").first()).toContainText("claude-code");

  await page.keyboard.press("m");
  await page.keyboard.type("Mine");
  await page.keyboard.press("Control+Enter");
  const mine = page.locator(".comment").nth(1);
  await expect(mine.locator(".who")).toHaveText(/Ann Okafor\s*via web/);
  await mine.hover();
  await mine.getByRole("button", { name: "Edit comment" }).click();
  await page.getByRole("textbox", { name: "Edit comment" }).fill("Mine, corrected");
  await page.keyboard.press("Control+Enter");
  await expect(mine.locator(".markdown")).toHaveText("Mine, corrected");
  await expect(mine.locator("header")).toContainText("edited");

  await page.keyboard.press("m");
  await page.keyboard.type("Half a");
  await topos("comment", "create", key, "Found it: the clock.");
  await expect(page.locator(".comment")).toHaveCount(3);
  await page.keyboard.type(" thought");
  await expect(newComment(page)).toHaveValue("Half a thought");
  await page.reload();
  await expect(newComment(page)).toHaveValue("Half a thought");

  await mine.hover();
  await mine.getByRole("button", { name: "Delete comment" }).click();
  await expect(page.locator(".comment")).toHaveCount(2);
});

test("a person labels, links and ties an issue without a mouse", async ({ page }) => {
  const key = await create("Tied to others");
  const other = await create("In the way");
  await topos("call", "create_label", "name=web");
  await topos("call", "create_label", "name=slow");
  await openIssue(page, key);
  await page.keyboard.press("l");
  await page.keyboard.press("Enter");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  await expect(field(page, "labels")).toHaveText(/slow\s*web/);

  await page.keyboard.press("Control+k");
  await page.keyboard.type("blocked by");
  await page.keyboard.press("Enter");
  await page.keyboard.type("way");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "Blocked by" })).toContainText(other);

  await page.keyboard.press("Control+k");
  await page.keyboard.type("add link");
  await page.keyboard.press("Enter");
  await page.keyboard.type("javascript:alert(1)");
  await page.keyboard.press("Enter");
  await expect(page.locator(".links")).toContainText("must start with https://");
  await page.keyboard.press("Control+a");
  await page.keyboard.type("https://github.com/acme/api/pull/7");
  await page.keyboard.press("Enter");
  await expect(page.locator(".links a")).toHaveAttribute("rel", "noopener noreferrer nofollow");

  await openIssue(page, other);
  await expect(page.getByRole("region", { name: "Blocks" })).toContainText(key);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("blocked by");
  await page.keyboard.press("Enter");
  await page.keyboard.type("tied to");
  await page.keyboard.press("Enter");
  await expect(page.locator(".refusals")).toContainText(`Could not update ${other}:`);
  await page.keyboard.press("Escape");
  await expect(page.locator(".refusals")).toBeEmpty();
  const view = await topos("issue", "view", key);
  expect(view).toContain("https://github.com/acme/api/pull/7");
  expect(view).toContain(other);
});

// oxlint-disable-next-line max-lines-per-function -- one issue goes through all of it, and each step starts where the last one ended
test("an issue goes to the trash, to another team and into another issue", async ({ page }) => {
  await topos("call", "create_team", "key=OPS", "name=Operations");
  const key = await create("It moves around", "--description", "First text.");
  await topos("issue", "edit", key, "--description", "Second text.", "--description-version", "1");
  await openIssue(page, key);
  await page.keyboard.press("Shift+E");
  await page.keyboard.type("5");
  await page.keyboard.press("Enter");
  await expect(page.locator(".trail")).toContainText("set estimate to 5");
  // Escape gives up what is typed.
  await page.keyboard.press("Shift+E");
  await page.keyboard.type("7");
  await page.keyboard.press("Escape");
  await expect(field(page, "estimate")).toHaveText(/^5\b/);
  await page.keyboard.press("Shift+D");
  await page.keyboard.type("2030-12-31");
  await page.keyboard.press("Enter");
  await expect(field(page, "due-date")).toHaveText("31 Dec 2030");

  await page.getByRole("button", { name: "Version history" }).click();
  await page.getByRole("button", { name: "Version 1" }).click();
  await page.locator(".versions .markdown").click();
  await page.keyboard.press("Escape");
  await expect(page.locator(".versions")).toHaveCount(0);
  await page.getByRole("button", { name: "Version history" }).click();
  await page.getByRole("button", { name: "Version 1" }).click();
  await expect(page.locator(".versions .markdown")).toHaveText("First text.");
  await page.getByRole("button", { name: "Restore version" }).click();
  await expect(drawn(page)).toHaveText("First text.");

  await page.keyboard.press("Control+Backspace");
  await expect(page.getByText(`Moved ${key} to trash.`)).toBeVisible();
  await expect.poll(() => topos("issue", "list", "trashed:yes")).toContain(key);
  await page.goBack();
  await expect(page.locator("main")).toContainText(`${key} is in trash`);
  await expect(page.getByRole("button", { name: "Restore" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(drawn(page)).toHaveText("First text.");

  await page.keyboard.press("Control+k");
  await page.keyboard.type("another team");
  await page.keyboard.press("Enter");
  await page.keyboard.type("oper");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/issue\/OPS-\d+$/);
  await expect(page.getByRole("heading", { level: 1 }).last()).toHaveText("It moves around");

  const stays = await create("The one that stays");
  const question = page.getByRole("dialog", { name: new RegExp(`^Merge OPS-\\d+ into ${stays}$`) });
  const ask = async () => {
    await page.keyboard.press("Control+k");
    await page.keyboard.type("merge");
    await page.keyboard.press("Enter");
    await page.keyboard.type("that stays");
    await expect(page.getByRole("option").first()).toContainText(stays);
    await page.keyboard.press("Enter");
    await expect(question).toContainText(`version history move to ${stays}`);
    await expect(question.getByRole("button", { name: "Cancel" })).toBeFocused();
  };
  await ask();
  await page.keyboard.press("Enter");
  await expect(question).toBeHidden();
  await expect(page.getByRole("heading", { level: 1 }).last()).toHaveText("It moves around");
  await expect(page).toHaveURL(/issue\/OPS-\d+$/);
  await ask();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`issue/${stays}$`));
  await expect(page.locator(".comment")).toContainText("First text.");
  const history = page.locator(".trail");
  await expect(history).toContainText(/merged OPS-\d+/);
  await expect(history).toContainText(/created issue \((ENG|OPS)-\d+\)/);
  await expect(history).not.toContainText("removed the id");

  // Every text of the issue that is gone can still be read and put back.
  await page.getByRole("button", { name: "Version history" }).click();
  await page.getByRole("button", { name: /^OPS-\d+, version 2$/ }).click();
  await expect(page.locator(".versions .markdown")).toHaveText("Second text.");
  await page.getByRole("button", { name: "Restore version" }).click();
  await expect(drawn(page)).toHaveText("Second text.");
});

test("what an agent changes and deletes of a person's comment is signed and comes back", async ({ page }) => {
  const key = await create("A person wrote here");
  await openIssue(page, key);
  await page.keyboard.press("m");
  await page.keyboard.type("My own words");
  await page.keyboard.press("Control+Enter");
  const comment = page.locator(".comment");
  await expect(comment.locator(".markdown")).toHaveText("My own words");
  const id = (await comment.getAttribute("id"))!.replace("comment-", "");

  await topos("comment", "edit", id, "The agent's words");
  await expect(comment.locator(".markdown")).toHaveText("The agent's words");
  await expect(comment.locator("header .who").first()).toHaveText(/Ann Okafor\s*via web/);
  await expect(comment.locator("header")).toContainText(/edited by\s*claude-code\s*agent of Ann Okafor/);
  const trail = page.locator(".trail");
  await expect(trail.locator(".changed").last()).toContainText(/claude-code.*edited comment/);
  await comment.hover();
  await comment.getByRole("button", { name: "Version history" }).click();
  await comment.getByRole("button", { name: "Version 1" }).click();
  await expect(comment.locator(".versions .markdown")).toHaveText("My own words");
  await comment.getByRole("button", { name: "Restore version" }).click();
  await expect(page.getByRole("textbox", { name: "Edit comment" })).toHaveValue("My own words");
  await page.keyboard.press("Control+Enter");
  await expect(comment.locator(".markdown")).toHaveText("My own words");

  await topos("comment", "delete", id);
  await expect(comment).toHaveCount(0);
  await expect(trail).toContainText(/claude-code.*deleted comment/);
  const gone = trail.getByRole("group", { name: "deleted comment" });
  await gone.getByRole("button", { name: "Show comment" }).click();
  await expect(gone.locator(".markdown")).toHaveText("My own words");
  await gone.getByRole("button", { name: "Restore" }).click();
  await expect(comment.locator(".markdown")).toHaveText("My own words");
  await expect(gone).toHaveCount(0);
  await expect(trail).toContainText("restored comment");
});

test("a person puts an issue into a project, a milestone and a cycle", async ({ page }) => {
  await topos("project", "create", "Faster search", "--team", "ENG");
  await topos("milestone", "create", "Faster search", "Beta");
  await topos("call", "update_team", "team=ENG", `cycles={"weeks": 2, "starts_on": "2026-01-05", "time_zone": "UTC"}`);
  const key = await create("Part of a plan");
  await openIssue(page, key);
  await page.keyboard.press("Shift+M");
  await expect(page.locator("dialog")).toContainText("No options.");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Shift+P");
  await page.keyboard.type("faster");
  await page.keyboard.press("Enter");
  await expect(field(page, "project")).toHaveText("Faster search");
  await page.keyboard.press("Shift+M");
  await page.keyboard.type("beta");
  await page.keyboard.press("Enter");
  await expect(field(page, "milestone")).toHaveText("Beta");
  await page.keyboard.press("Shift+C");
  await page.keyboard.type("active");
  await page.keyboard.press("Enter");
  await expect(field(page, "cycle")).toHaveText("Cycle 1");
  await expect(page.locator(".trail")).toContainText("set project to Faster search");
  await expect(page.locator(".refusals")).toBeEmpty();

  // A draft from before takes the parent and its project.
  await page.keyboard.press("c");
  await page.keyboard.type("Left over");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Sub-issue" }).click();
  const dialog = page.getByRole("dialog", { name: "New issue" });
  await expect(dialog.getByRole("textbox", { name: "Title" })).toHaveValue("Left over");
  await expect(dialog).toContainText(`Sub-issue of ${key}`);
  await expect(dialog.getByRole("button", { name: "Project: Faster search" })).toBeVisible();
  await dialog.getByRole("button", { name: "Remove parent" }).click();
  await expect(dialog).not.toContainText("Sub-issue of");
  await dialog.getByRole("button", { name: "Discard" }).click();
});

test("hostile Markdown does nothing", async ({ page }) => {
  const hostile = [
    '<script>window.hacked = "script"</script>',
    'Text <img src=x onerror="window.hacked = 1"> and <b>bold</b>',
    "[one](javascript:window.hacked=2) [two](<java\tscript:window.hacked=3>) [three](data:text/html,x)",
    "[four](//evil.test) ![five](https://evil.test/pixel.png)",
    '<div style="position:fixed;inset:0;background:red">over the page</div>',
    '<iframe src="https://evil.test"></iframe><style>body{display:none}</style>',
    "<!-- hidden from people -->",
    `${">".repeat(3000)} deep`,
    "https://evil.test/<script>window.hacked=4</script>",
  ].join("\n\n");
  const key = await create("<img src=x onerror=window.hacked=5>", "--description", hostile);
  await topos("comment", "create", key, hostile);
  const outside: string[] = [];
  const problems: string[] = [];
  page.on("request", (request) => {
    if (!request.url().startsWith(process.env.TOPOS_URL!)) outside.push(request.url());
  });
  page.on("console", (message) => {
    if (message.type() === "error") problems.push(message.text());
  });
  page.on("pageerror", (error) => problems.push(String(error)));
  await openIssue(page, key);
  await expect(drawn(page)).toContainText("hidden from people");
  await expect(drawn(page)).toContainText('<script>window.hacked = "script"</script>');
  await expect(drawn(page).locator("script, img, iframe, style, div:not(.table), b")).toHaveCount(0);
  const links = await drawn(page)
    .locator("a")
    .evaluateAll((links) => links.map((link) => [link.getAttribute("href"), link.getAttribute("rel")]));
  const rel = "noopener noreferrer nofollow";
  expect(links).toEqual([
    ["https://evil.test/pixel.png", rel],
    ["https://evil.test/", rel],
  ]);
  await expect(page.locator(".comment .markdown")).toContainText("hidden from people");
  await expect(page.locator(".comment").locator("script, img, iframe, style")).toHaveCount(0);
  expect(await page.evaluate(() => "hacked" in window)).toBe(false);
  await page.keyboard.press("p");
  await page.keyboard.type("urgent");
  await page.keyboard.press("Enter");
  await expect(field(page, "priority")).toHaveText("Urgent");
  expect(outside).toEqual([]);
  expect(problems).toEqual([]);
});

test("what a person types survives a closed tab", async ({ page, context }) => {
  await open(page, active);
  await expect(page.locator(".issue").first()).toBeVisible();
  await page.keyboard.press("c");
  await page.keyboard.type("Half an iss");
  await page.keyboard.press("Tab");
  await page.keyboard.type("and half a text");
  await page.close();
  const later = await context.newPage();
  await open(later, active);
  await expect(later.locator(".issue").first()).toBeVisible();
  await later.keyboard.press("c");
  await expect(later.getByRole("textbox", { name: "Title" })).toHaveValue("Half an iss");
  await expect(text(later)).toHaveValue("and half a text");
  await later.getByRole("button", { name: "Discard" }).click();
  await later.keyboard.press("c");
  await expect(later.getByRole("textbox", { name: "Title" })).toHaveValue("");
});

test("a create whose answer is lost makes one issue", async ({ page }) => {
  await open(page, active);
  await expect(page.locator(".issue").first()).toBeVisible();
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
  await expect(page.locator(".message a")).toBeVisible();
  expect(sent).toBe(2);
  const list = await topos("issue", "list", '"Only once"');
  expect(list.match(/Only once/g)).toHaveLength(1);
});

test("the palette finds an issue and runs a command", async ({ page }) => {
  const key = await create("A needle in the haystack");
  await open(page, active);
  await expect(page.locator(".issue").first()).toBeVisible();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("needle hay");
  await expect(page.getByRole("option").first()).toContainText(key);
  await page.keyboard.press("Enter");
  await expect(page.locator("header .key")).toHaveText(key);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("set parent");
  await page.keyboard.press("Enter");
  await page.keyboard.type("ENG-1");
  await expect(page.getByRole("option").first()).toContainText("Issue number 1");
  await page.keyboard.press("Enter");
  await expect(page.locator(".parent a")).toContainText("ENG-1 ");
  await page.locator(".parent a").click();
  await expect(page.locator(".sub-issues")).toContainText("A needle in the haystack");
});

test("the palette finds an issue by its texts and by its meaning", async ({ page }) => {
  const described = await create("One thing", "--description", "The zeppelin loses gas over the sea.");
  const discussed = await create("Another thing");
  await topos("comment", "create", discussed, "The tachometer reads zero.");
  await open(page, active);
  await expect(page.locator(".issue").first()).toBeVisible();
  const found = (key: string) => page.getByRole("option").filter({ hasText: key });
  await page.keyboard.press("Control+k");
  await page.keyboard.type("zeppelin");
  // Embedding model shares CPU with concurrent builds on this host.
  const slow = { timeout: 15_000 };
  await expect(found(described)).toContainText("loses gas over the sea", slow);
  await page.getByRole("combobox").last().fill("tachometer");
  await expect(found(discussed)).toContainText("Comment: The tachometer reads zero.", slow);
  // Embeddings are generated asynchronously after creation.
  await expect(async () => {
    await page.getByRole("combobox").last().fill("");
    await page.getByRole("combobox").last().fill("airship leaking");
    await expect(found(described)).toContainText("Similar:", { timeout: 5_000 });
  }).toPass();

  // Local matches stay above async server results so Enter picks the visible first row.
  await page.getByRole("combobox").last().fill("another thing");
  await expect(page.getByRole("option").first()).toContainText(discussed);
  await page.keyboard.press("Enter");
  await expect(page.locator("header .key")).toHaveText(discussed);

  await page.route("**/api/v1/search?*", (route) => route.abort());
  await page.keyboard.press("Control+k");
  await page.keyboard.type("one thing");
  await expect(page.getByRole("option").first()).toContainText(described);
  await expect(page.locator("dialog")).toContainText("searching local titles and keys only", slow);
});

test("an address that names no issue says so", async ({ page }) => {
  await open(page, "/e2e/issue/ENG-9999");
  await expect(page.locator("main")).toContainText("ENG-9999 not found");
  await open(page, "/other/issue/ENG-1");
  await expect(page.locator("main")).toContainText("Access denied");
});

test("a person reads, comments and changes a status on a phone", async ({ page }) => {
  const table = "| a | b |\n|---|---|\n| 1 | " + "wide".repeat(60) + " |";
  const code = "```\n" + "long ".repeat(60) + "\n```";
  const title = "A title that is long enough to need more than one line on a phone";
  const key = await create(title, "--description", `Text.\n\n${table}\n\n${code}`);
  await page.setViewportSize({ width: 375, height: 667 });
  await open(page, "/e2e/issues?group=none&sort=-created");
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
