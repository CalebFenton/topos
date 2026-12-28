import { type Page, expect } from "@playwright/test";
import { heading, newComment, openIssue, pick } from "./page";
import { mails } from "./sign-in";
import { test } from "./workspace";

// e2e/run sets TOPOS_MAIL_DELAY=1 so unread inbox items trigger mail after 1 s.

const unread = (page: Page) => page.getByRole("list", { name: "Unread" });
const line = (page: Page, title: string) => page.locator(".inbox li", { hasText: title });
const count = (page: Page) => page.locator("#sidebar .waits");
const isCurrent = (page: Page, title: string) => expect(line(page, title)).toHaveAttribute("aria-current", "true");
const nothing = (page: Page) => page.getByText("No unread notifications.");

test("what an agent asks of its person comes into the open inbox", async ({ page, workspace }) => {
  const { agent } = workspace;
  await page.goto("inbox");
  await expect(nothing(page)).toBeVisible();
  const [assigned, mentioned, review, taken] = await agent.issues(
    { title: "Assigned" },
    { title: "Asked" },
    { title: "Ready" },
    { title: "Taken" },
  );
  await agent.edit(taken, { status: "In Progress", expect: { status: "Backlog" } });
  await agent.edit(assigned, { assignee: "ann" });
  // The words of the CLI on purpose: this is how agents ask.
  await workspace.cli("comment", "create", mentioned, "Which of the two, @ann?");
  await agent.edit(review, { status: "In Review" });
  await expect(line(page, "Assigned")).toContainText("agent of Ann Okafor assigned it to you");
  await expect(line(page, "Asked")).toContainText("mentioned you");
  await expect(line(page, "Asked")).toContainText("Which of the two, @ann?");
  await expect(line(page, "Ready")).toContainText("moved it to review");
  await expect(unread(page).locator("li")).toHaveCount(3);
  await expect(count(page)).toHaveText("3");
  await agent.comment(mentioned, "@ann, **this** one: `cache.rs`?");
  await expect(line(page, "Asked")).toContainText("@ann, this one: cache.rs?");
  await agent.comment(review, `@ann ${"a long question ".repeat(30)}`);
  await expect(line(page, "Ready")).toContainText("a long question");
  const over = await page.locator(".inbox").evaluate((box) => box.scrollWidth - box.clientWidth);
  expect(over).toBe(0);
});

test("what a person does is no news to that person", async ({ page, workspace }) => {
  const { ann, agent } = workspace;
  const key = await agent.issue("Her own", { assignee: "ann" });
  await page.goto("inbox");
  await expect(line(page, "Her own").locator(".happened")).toHaveCount(1);
  await ann.edit(key, { assignee: null });
  await ann.edit(key, { assignee: "ann" });
  await ann.comment(key, "I will look, @ann");
  // Final agent comment acts as a sync barrier proving Ann's own writes created no inbox entries.
  await agent.comment(key, "Thanks, @ann.");
  await expect(line(page, "Her own")).toContainText("Thanks, @ann.");
  await expect(line(page, "Her own").locator(".happened")).toHaveCount(2);
});

test("the keys lead through the unread issues, and back", async ({ page, workspace }) => {
  // One after the other: the newest notification is the first line.
  for (const title of ["First", "Second", "Third"]) await workspace.agent.issue(title, { assignee: "ann" });
  await page.goto("inbox");
  await expect(count(page)).toHaveText("3");
  await isCurrent(page, "Third");
  await pick(page, "p", "urgent");
  await expect(line(page, "Third").locator(".urgent")).toBeVisible();

  await page.keyboard.press("Enter");
  await expect(heading(page)).toHaveText("Third");
  await expect(count(page)).toHaveText("2");
  await page.keyboard.press("j");
  await expect(heading(page)).toHaveText("Second");
  await expect(count(page)).toHaveText("1");
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/\/inbox$/);
  await isCurrent(page, "First");
  await page.keyboard.press("u");
  await expect(nothing(page)).toBeVisible();
  await page.keyboard.press("k");
  await isCurrent(page, "Second");
  await page.keyboard.press("u");
  await expect(unread(page).locator("li")).toHaveCount(1);
  await page.reload();
  await expect(unread(page).locator("li")).toHaveCount(1);
});

test("a key marks everything as read, and another one takes that back", async ({ page, workspace }) => {
  for (const title of ["One", "Two"]) await workspace.agent.issue(title, { assignee: "ann" });
  await page.goto("inbox");
  await expect(count(page)).toHaveText("2");
  await page.keyboard.press("Shift+U");
  await expect(nothing(page)).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(page.getByText("Marked as unread.")).toBeVisible();
  await expect(unread(page).locator("li")).toHaveCount(2);
  await page.keyboard.press("u");
  await expect(unread(page).locator("li")).toHaveCount(1);
  await page.keyboard.press("Control+z");
  await expect(unread(page).locator("li")).toHaveCount(2);
});

test("an issue opens at the unread comment, and later at its top", async ({ page, workspace }) => {
  const { ann, agent } = workspace;
  const key = await agent.issue("A long story");
  for (let n = 1; n <= 12; n++) await ann.comment(key, `Night ${n}\n\nkilled\n\nagain`);
  await agent.comment(key, "Which of the two, @ann?");
  await agent.comment(key, "I go on with the first.");
  await page.goto("inbox");
  await expect(count(page)).toHaveText("1");
  await page.keyboard.press("Enter");
  await expect(page.locator(".comment", { hasText: "Which of the two" })).toBeInViewport({ ratio: 1 });
  await expect(page.locator(".comment.new")).toHaveCount(1);
  await expect(page.locator(".comment", { hasText: /^.*Night 1$/ })).not.toBeInViewport();
  // The open page has marked it as read.
  await expect(count(page)).toHaveCount(0);
  await page.keyboard.press("j");
  await expect(nothing(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Enter");
  await expect(page.locator(".comment")).toHaveCount(14);
  await expect(page.locator(".comment.new")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "A long story" })).toBeInViewport();
});

test("a command of the palette moves the focus, and a dialog gives it back to the page", async ({
  page,
  workspace,
}) => {
  await openIssue(page, await workspace.ann.issue("Under the keys"));
  await page.keyboard.press("s");
  await expect(page.getByRole("dialog", { name: "Change status" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("main")).toBeFocused();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("write a comment");
  await page.keyboard.press("Enter");
  await expect(newComment(page)).toBeFocused();
  await page.keyboard.type("The first");
  await expect(newComment(page)).toHaveValue("The first");
});

test("an issue that is only a title is read with one key, and a new title is news", async ({ page, workspace }) => {
  const key = await workspace.agent.issue("Only a title");
  const mark = page.locator(".read-by");
  await openIssue(page, key);
  await expect(mark).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(mark).toContainText("Read by you");
  await expect(page.locator(".trail")).toContainText("marked read");
  await expect.poll(() => workspace.ann.titles("read:yes")).toEqual(["Only a title"]);
  await page.keyboard.press("v");
  await expect(mark).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(mark).toContainText("Read by you");
  await expect.poll(() => workspace.ann.titles("read:yes")).toEqual(["Only a title"]);
  await page.goto("inbox");
  await workspace.agent.edit(key, { title: "Another title" });
  await expect(line(page, "Another title")).toContainText("changed its title or description");
  await page.keyboard.press("Enter");
  await expect(mark).toContainText("Updated since Ann Okafor read");
  await expect(mark).not.toContainText("version");
});

test("an issue of hers that an agent trashes comes into the inbox, and back from there", async ({
  page,
  workspace,
}) => {
  const key = await workspace.ann.issue("She wrote this");
  await page.goto("inbox");
  await expect(nothing(page)).toBeVisible();
  await workspace.agent.delete(`issues/${key}`);
  await expect(line(page, "She wrote this")).toContainText("agent of Ann Okafor moved it to the trash");
  await expect(line(page, "She wrote this")).toContainText("(in trash)");
  await page.keyboard.press("Enter");
  await expect(page.locator("main")).toContainText(`${key} is in trash`);
  await expect(count(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Restore" }).click();
  await expect(heading(page)).toHaveText("She wrote this");
});

test("everybody sees which text a person has read", async ({ page, workspace }) => {
  const dana = await workspace.join("dana", "Dana Reyes");
  const key = await workspace.agent.issue("What the agent believes", { description: "It is the cache." });
  await openIssue(page, key);
  await openIssue(dana, key);
  await page.keyboard.press("v");
  await expect(page.locator(".read-by")).toContainText("Read by you");
  await expect(dana.locator(".read-by")).toContainText("Read by Ann Okafor");
  await expect(dana.locator(".trail")).toContainText("marked read");
  await workspace.agent.edit(key, { description: "It is the disk.", descriptionVersion: 1 });
  for (const at of [page, dana]) {
    await expect(at.locator(".read-by")).toHaveText("Updated since Ann Okafor read v1");
  }
});

test("a subscriber gets news in the inbox and by mail", async ({ workspace }) => {
  const dana = await workspace.join("dana", "Dana Reyes");
  await dana.goto("settings/people");
  await dana.getByLabel("Email unread inbox notifications").check();
  const key = await workspace.ann.issue("Followed");
  await openIssue(dana, key);
  await dana.keyboard.press("Shift+S");
  await expect(dana.getByRole("button", { name: /^Subscribers: .*Dana Reyes.* Unsubscribe$/ })).toBeVisible();
  await dana.goto("issues");
  await expect(dana.locator(".issue")).toHaveCount(1);
  await workspace.ann.comment(key, "It was the disk after all");
  await expect(count(dana)).toHaveText("1");
  await expect.poll(async () => (await mails(workspace.address("dana"))).join()).toContain("It was the disk after all");
});

test("email notifications are off by default, and a person can opt in and out", async ({ page, workspace }) => {
  await page.goto("settings/people");
  const box = page.getByLabel("Email unread inbox notifications");
  await expect(box).not.toBeChecked();
  expect(await workspace.ann.get("users/ann")).toMatchObject({ mail: false });
  await box.check();
  await expect.poll(() => workspace.ann.get("users/ann")).toMatchObject({ mail: true });
  await box.uncheck();
  await expect.poll(() => workspace.ann.get("users/ann")).toMatchObject({ mail: false });
});
