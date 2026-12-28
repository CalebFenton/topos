import { type Page, type Route, expect } from "@playwright/test";
import { description, drawn, fault, field, newComment, open, openIssue, pick, quiet } from "./page";
import { test } from "./workspace";

const saved = (page: Page) => page.locator(".description .save-state");
const comment = (page: Page) => page.locator(".comment");
const conflict = (page: Page) => page.locator(".conflict");

test.describe("a description", () => {
  test("is edited in place, and saves itself", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("In place", { description: "First.\n\nThe second paragraph." });
    await openIssue(page, key);
    const box = (await drawn(page).boundingBox())!;
    await drawn(page).getByText("The second paragraph.").click();
    await expect(description(page)).toBeFocused();
    // The words stay where they were.
    const padding = await description(page).evaluate((area) => parseFloat(getComputedStyle(area).paddingTop));
    expect((await description(page).boundingBox())!.y + padding).toBeCloseTo(box.y, 0);
    // The caret is at the clicked paragraph.
    await page.keyboard.type("One. ");
    await expect(saved(page)).toHaveText("Saved");
    await expect(description(page)).toBeFocused();
    await page.keyboard.type("Two. ");
    await expect(saved(page)).toHaveText("Saving…");
    await expect(saved(page)).toHaveText("Saved");
    await page.keyboard.press("Escape");
    await expect(drawn(page)).toContainText("One. Two. The second paragraph.");
    expect((await workspace.ann.read(key)).description).toBe("First.\n\nOne. Two. The second paragraph.");
    // Both saves are one visit, so history has only the text from before it.
    await page.getByRole("button", { name: "Version history" }).click();
    await expect(page.locator(".versions > li")).toHaveCount(1);
    await expect(page.locator(".versions")).toContainText("Version 1");
  });

  test("has boxes that a click ticks for everyone", async ({ page, context, workspace }) => {
    const key = await workspace.ann.issue("With boxes", { description: "- [x] Done\n- [ ] Still to do" });
    const other = await context.newPage();
    await openIssue(other, key);
    await openIssue(page, key);
    const boxes = (at: Page) => drawn(at).getByRole("checkbox");
    await boxes(page).nth(1).click();
    await expect(boxes(page).nth(1)).toBeChecked();
    await expect(description(page)).toHaveCount(0);
    await expect(boxes(other).nth(1)).toBeChecked();
    await boxes(page).nth(0).click();
    await expect(boxes(other).nth(0)).not.toBeChecked();
    expect((await workspace.ann.read(key)).description).toBe("- [ ] Done\n- [x] Still to do");
  });

  test("gets an earlier version back", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("With a past", { description: "First text." });
    await workspace.agent.edit(key, { description: "Second text.", descriptionVersion: 1 });
    await openIssue(page, key);
    const history = page.getByRole("button", { name: "Version history" });
    await history.click();
    await page.getByRole("button", { name: "Version 1" }).click();
    await page.locator(".versions .markdown").click();
    await page.keyboard.press("Escape");
    await expect(page.locator(".versions")).toHaveCount(0);
    await history.click();
    await page.getByRole("button", { name: "Version 1" }).click();
    await expect(page.locator(".versions .markdown")).toHaveText("First text.");
    await page.getByRole("button", { name: "Restore version" }).click();
    await expect(drawn(page)).toHaveText("First text.");
    await expect.poll(async () => (await workspace.ann.read(key)).description).toBe("First text.");
  });
});

test.describe("a description that someone else saves", () => {
  test("in another tab loses neither text", async ({ page, context, workspace }) => {
    const key = await workspace.ann.issue("Two people write", { description: "Both start here." });
    const other = await context.newPage();
    await openIssue(page, key);
    await openIssue(other, key);
    await page.keyboard.press("e");
    await description(page).fill("Both start here.\nMine.");
    await other.keyboard.press("e");
    await description(other).fill("Both start here.\nTheirs.");
    await other.keyboard.press("Control+Enter");
    await expect(drawn(other)).toContainText("Theirs.");
    await expect(conflict(page)).toContainText("Ann Okafor");
    await expect(conflict(page).locator(".new")).toHaveText("Theirs.");
    await expect(description(page)).toHaveValue("Both start here.\nMine.");

    // The draft waits for a choice, also after a visit elsewhere.
    await page.reload();
    await expect(conflict(page)).toBeVisible();
    await expect(description(page)).toHaveValue("Both start here.\nMine.");
    await description(page).fill("Both start here.\nMine.\nTheirs.");
    await page.getByRole("button", { name: "Replace with mine" }).click();
    await expect(drawn(other)).toContainText("Mine.");
    expect((await workspace.ann.read(key)).description).toBe("Both start here.\nMine.\nTheirs.");
  });

  test("while it is on its way to the server shows both texts", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("An agent is faster", { description: "Old." });
    await openIssue(page, key);
    await page.keyboard.press("e");
    await description(page).fill("Mine.");
    // Commit the agent's edit right before the page's PATCH reaches the server.
    await page.route("**/api/v1/issues/*", async (route) => {
      if (route.request().method() === "PATCH") {
        await workspace.agent.edit(key, { description: "Theirs.", descriptionVersion: 1 });
      }
      await route.continue();
    });
    await page.keyboard.press("Control+Enter");
    await expect(conflict(page)).toContainText("Theirs.");
    await expect(description(page)).toHaveValue("Mine.");
    // The key that saves has nothing to save before the person chooses, and says so.
    await description(page).fill("Mine, still.");
    await page.keyboard.press("Control+Enter");
    await expect(page.locator(".description .failure")).toContainText("Choose which version to keep");
    await expect(description(page)).toBeFocused();
    await page.getByRole("button", { name: "Keep saved text" }).click();
    await expect(drawn(page)).toHaveText("Theirs.");
    await expect(page.locator(".description .failure")).toHaveCount(0);
  });
});

test.describe("a description that cannot be saved", () => {
  test("because the page is offline survives a reload, and is saved later", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("On a train", { description: "Old." });
    await openIssue(page, key);
    const isSave = { times: 0 };
    await page.route("**/api/v1/issues/*", async (route) => {
      if (route.request().method() !== "PATCH") return route.continue();
      isSave.times += 1;
      return route.abort();
    });
    await page.keyboard.press("e");
    await description(page).fill("Written in a tunnel.");
    await expect(saved(page)).toHaveText("Offline — saved locally");
    expect(isSave.times).toBeGreaterThan(0);
    await page.unroute("**/api/v1/issues/*");
    await page.reload();
    await expect(drawn(page)).toHaveText("Written in a tunnel.");
    await expect.poll(async () => (await workspace.ann.read(key)).description).toBe("Written in a tunnel.");
  });

  test("goes out once and as it was written last, after a visit elsewhere", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("Left and opened again", { description: "Old." });
    const line = page.locator(".issue", { hasText: "Left and opened again" });
    await open(page);
    await line.click();
    await expect(drawn(page)).toHaveText("Old.");
    const stop = (route: Route) => (route.request().method() === "PATCH" ? route.abort() : route.fallback());
    await page.route("**/api/v1/issues/*", stop);
    await page.keyboard.press("e");
    await description(page).fill("First.");
    await expect(saved(page)).toHaveText("Offline — saved locally");
    // Within the app, so that the page goes on trying to send it.
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    await line.click();
    await expect(drawn(page)).toHaveText("First.");
    await expect(saved(page)).toHaveText("Offline — saved locally");
    await page.keyboard.press("e");
    await description(page).fill("Second.");

    const sent: string[] = [];
    page.on("request", (request) => {
      if (request.method() === "PATCH") sent.push(request.postDataJSON().description);
    });
    await page.unroute("**/api/v1/issues/*", stop);
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await expect.poll(async () => (await workspace.ann.read(key)).description).toBe("Second.");
    await expect(saved(page)).toHaveText("Saved");
    await expect(conflict(page)).toHaveCount(0);
    expect(sent).toEqual(["First.", "Second."]);
    const drafts = () => Object.keys(localStorage).filter((name) => name.startsWith("draft:"));
    await expect.poll(() => page.evaluate(drafts)).toEqual([]);
  });

  test("because the server fails says so, and not that the page is offline", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("A fault", { description: "Old." });
    await openIssue(page, key);
    await page.route("**/api/v1/issues/*", (route) =>
      route.request().method() === "PATCH" ? fault(route) : route.continue(),
    );
    await page.keyboard.press("e");
    await description(page).fill("Kept here.");
    const failure = page.locator(".description .failure");
    await expect(failure).toContainText("Could not save: It broke.");
    await expect(saved(page)).toBeEmpty();
    await expect(description(page)).toHaveValue("Kept here.");
    await page.unroute("**/api/v1/issues/*");
    await page.keyboard.press("Control+Enter");
    await expect(failure).toHaveCount(0);
    await expect.poll(async () => (await workspace.ann.read(key)).description).toBe("Kept here.");
  });
});

/** Writes a comment of Ann, and returns its ID. */
async function write(page: Page, words: string) {
  await page.keyboard.press("m");
  await page.keyboard.type(words);
  await page.keyboard.press("Control+Enter");
  const made = comment(page).filter({ hasText: words });
  await expect(made).toBeVisible();
  return (await made.getAttribute("id"))!.replace("comment-", "");
}

test.describe("a comment", () => {
  test("says who wrote it, an agent or a person", async ({ page, workspace }) => {
    const key = await workspace.agent.issue("Signed", { description: "Text." });
    // The words of the CLI on purpose: this is how agents write here.
    await workspace.cli("comment", "create", key, "Tried a longer timeout. It did not help.");
    await openIssue(page, key);
    const theirs = comment(page).first();
    await expect(theirs.locator(".who")).toHaveText(/claude-code\s*agent of Ann Okafor/);
    await expect(theirs.getByRole("img", { name: "Agent" })).toBeVisible();
    await expect(page.locator(".trail .changed").first()).toContainText("claude-code");
    await write(page, "Mine");
    await expect(comment(page).nth(1).locator(".who")).toHaveText(/Ann Okafor\s*via web/);
  });

  test("is edited and deleted by the person who wrote it", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("Corrected");
    await openIssue(page, key);
    await write(page, "Mine");
    await comment(page).hover();
    await comment(page).getByRole("button", { name: "Edit comment" }).click();
    await page.getByRole("textbox", { name: "Edit comment" }).fill("Mine, corrected");
    await page.keyboard.press("Control+Enter");
    await expect(comment(page).locator(".markdown")).toHaveText("Mine, corrected");
    await expect(comment(page).locator("header")).toContainText("edited");
    await comment(page).getByRole("button", { name: "Delete comment" }).click();
    await expect(comment(page)).toHaveCount(0);
    expect((await workspace.ann.get(`issues/${key}/comments`)).items).toEqual([]);
  });

  test("that an agent changes while a person edits it shows both texts", async ({ page, workspace }) => {
    await openIssue(page, await workspace.ann.issue("Overtaken"));
    const id = await write(page, "Old words");
    await comment(page).hover();
    await comment(page).getByRole("button", { name: "Edit comment" }).click();
    const box = page.getByRole("textbox", { name: "Edit comment" });
    await box.fill("My words");
    await workspace.agent.patch(`comments/${id}`, { body: "The agent's words" });
    await expect(conflict(page)).toContainText("The agent's words");
    await expect(box).toHaveValue("My words");
    await page.getByRole("button", { name: "Replace with mine" }).click();
    await expect(comment(page).locator(".markdown")).toHaveText("My words");
    expect((await workspace.ann.get(`comments/${id}`)).body).toBe("My words");
  });

  test("in the making survives a comment of an agent and a reload", async ({ page, workspace }) => {
    const key = await workspace.ann.issue("Half written");
    await openIssue(page, key);
    await page.keyboard.press("m");
    await page.keyboard.type("Half a");
    await workspace.agent.comment(key, "Found it: the clock.");
    await expect(comment(page)).toHaveCount(1);
    await page.keyboard.type(" thought");
    await expect(newComment(page)).toHaveValue("Half a thought");
    await page.reload();
    await expect(newComment(page)).toHaveValue("Half a thought");
  });
});

test.describe("a comment of a person", () => {
  test("that an agent edits is signed, and gets its text back", async ({ page, workspace }) => {
    await openIssue(page, await workspace.ann.issue("A person wrote here"));
    const id = await write(page, "My own words");
    await workspace.agent.patch(`comments/${id}`, { body: "The agent's words" });
    await expect(comment(page).locator(".markdown")).toHaveText("The agent's words");
    await expect(comment(page).locator("header .who").first()).toHaveText(/Ann Okafor\s*via web/);
    await expect(comment(page).locator("header")).toContainText(/edited by\s*claude-code\s*agent of Ann Okafor/);
    await expect(page.locator(".trail .changed").last()).toContainText(/claude-code.*edited comment/);
    await comment(page).hover();
    await comment(page).getByRole("button", { name: "Version history" }).click();
    await comment(page).getByRole("button", { name: "Version 1" }).click();
    await expect(comment(page).locator(".versions .markdown")).toHaveText("My own words");
    await comment(page).getByRole("button", { name: "Restore version" }).click();
    await expect(page.getByRole("textbox", { name: "Edit comment" })).toHaveValue("My own words");
    await page.keyboard.press("Control+Enter");
    await expect(comment(page).locator(".markdown")).toHaveText("My own words");
  });

  test("that an agent deletes can be read and restored", async ({ page, workspace }) => {
    await openIssue(page, await workspace.ann.issue("A person wrote here"));
    const id = await write(page, "My own words");
    await workspace.agent.delete(`comments/${id}`);
    await expect(comment(page)).toHaveCount(0);
    const activity = page.locator(".trail");
    await expect(activity).toContainText(/claude-code.*deleted comment/);
    const gone = activity.getByRole("group", { name: "deleted comment" });
    await gone.getByRole("button", { name: "Show comment" }).click();
    await expect(gone.locator(".markdown")).toHaveText("My own words");
    await gone.getByRole("button", { name: "Restore" }).click();
    await expect(comment(page).locator(".markdown")).toHaveText("My own words");
    await expect(gone).toHaveCount(0);
    await expect(activity).toContainText("restored comment");
  });
});

test("a new issue in the making survives a closed tab", async ({ page, context, workspace }) => {
  await workspace.ann.issue("Here before");
  await open(page);
  await page.keyboard.press("c");
  await page.keyboard.type("Half an iss");
  await page.keyboard.press("Tab");
  await page.keyboard.type("and half a text");
  await page.close();
  const later = await context.newPage();
  await open(later);
  await later.keyboard.press("c");
  const title = later.getByRole("textbox", { name: "Title" });
  await expect(title).toHaveValue("Half an iss");
  await expect(description(later)).toHaveValue("and half a text");
  await later.getByRole("button", { name: "Discard" }).click();
  await later.keyboard.press("c");
  await expect(title).toHaveValue("");
});

test("hostile Markdown does nothing", async ({ page, workspace }) => {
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
  const key = await workspace.agent.issue("<img src=x onerror=window.hacked=5>", { description: hostile });
  await workspace.agent.comment(key, hostile);
  await quiet(page);
  const outside: string[] = [];
  const problems: string[] = [];
  page.on("request", (request) => {
    if (!request.url().startsWith(process.env.TOPOS_URL!)) outside.push(request.url());
  });
  page.on("console", (message) => {
    if (message.type() === "error") problems.push(message.text());
  });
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
  await expect(comment(page).locator(".markdown")).toContainText("hidden from people");
  await expect(comment(page).locator("script, img, iframe, style")).toHaveCount(0);
  expect(await page.evaluate(() => "hacked" in window)).toBe(false);
  await pick(page, "p", "urgent");
  await expect(field(page, "priority")).toHaveText("Urgent");
  expect(outside).toEqual([]);
  expect(problems).toEqual([]);
});
