import { type Browser, type Page, expect } from "@playwright/test";
import { agent, topos } from "./page";
import { caller, mails, signIn, test } from "./sign-in";

// e2e/run sets TOPOS_MAIL_DELAY=1 so unread inbox items trigger mail after 1 s.

async function issue(title: string) {
  const line = await agent("issue", "create", title, "--team", "ENG", "--new");
  return line.split(" ")[0];
}

async function dana(browser: Browser, admin: Page) {
  await admin.goto("/e2e/settings/people");
  await admin.getByLabel("Email addresses").fill("dana@example.com");
  await admin.getByRole("button", { name: "Invite" }).click();
  await expect(admin.getByRole("cell", { name: "dana@example.com", exact: true })).toBeVisible();
  const context = await browser.newContext({
    storageState: { cookies: [], origins: [] },
    extraHTTPHeaders: caller(),
  });
  const page = await context.newPage();
  await page.goto("/");
  await signIn(page, "dana@example.com");
  await page.getByLabel("Display name").fill("Dana Reyes");
  await page.getByRole("button", { name: "Join" }).click();
  await expect(page.getByText("No unread notifications.")).toBeVisible();
  return page;
}

const unread = (page: Page) => page.getByRole("list", { name: "Unread" });
const line = (page: Page, key: string) => page.locator(".inbox li", { has: page.getByText(key, { exact: true }) });
const count = (page: Page) => page.locator("#sidebar .waits");

async function empty(page: Page) {
  await page.goto("/e2e/inbox");
  const nothing = page.getByText("No unread notifications.");
  await expect(unread(page).or(nothing)).toBeVisible();
  await page.keyboard.press("Shift+U");
  await expect(nothing).toBeVisible();
}

test("what an agent asks of its person waits in the open inbox", async ({ page }) => {
  await empty(page);
  const [assigned, mentioned, review] = [await issue("Assigned"), await issue("Asked"), await issue("Done")];
  const taken = await issue("Taken");
  await agent("issue", "edit", taken, "--status", "In Progress", "--expect", "status=Backlog");

  await agent("issue", "edit", assigned, "--assignee", "ann");
  await agent("comment", "create", mentioned, "Which of the two, @ann?");
  await agent("issue", "edit", review, "--status", "In Review");
  await expect(line(page, assigned)).toContainText("agent of Ann Okafor assigned it to you");
  await expect(line(page, mentioned)).toContainText("mentioned you");
  await expect(line(page, mentioned)).toContainText("Which of the two, @ann?");
  await expect(line(page, review)).toContainText("moved it to review");
  await expect(unread(page).locator("li")).toHaveCount(3);
  await expect(unread(page).locator(".happened")).toHaveCount(3);
  await expect(count(page)).toHaveText("3");
  const hers = await topos("issue", "list", "assignee:me");
  expect(hers).toContain(assigned);
  expect(hers).not.toContain(taken);
  await agent("comment", "create", review, `@ann ${"a long question ".repeat(30)}`);
  await expect(line(page, review)).toContainText("a long question");
  const over = await page.locator(".inbox").evaluate((box) => box.scrollWidth - box.clientWidth);
  expect(over).toBe(0);

  await agent("comment", "create", mentioned, "@ann, **this** one: `cache.rs`?");
  await expect(line(page, mentioned)).toContainText("@ann, this one: cache.rs?");

  // Final agent comment acts as a sync barrier proving Ann's own writes created no inbox entries.
  await topos("issue", "edit", assigned, "--assignee", "none");
  await topos("issue", "edit", assigned, "--assignee", "ann");
  await topos("comment", "create", assigned, "I will look, @ann");
  await agent("comment", "create", assigned, "Thanks, @ann.");
  await expect(line(page, assigned)).toContainText("Thanks, @ann.");
  await expect(line(page, assigned).locator(".happened")).toHaveCount(2);
});

test("the keys lead through what waits, and back", async ({ page }) => {
  await empty(page);
  const keys = [await issue("First"), await issue("Second"), await issue("Third")];
  for (const key of keys) await agent("issue", "edit", key, "--assignee", "ann");
  await page.goto("/e2e/issues");
  await expect(count(page)).toHaveText("3");
  await page.keyboard.press("Shift+I");
  const [first, second, third] = keys;
  await expect(line(page, third)).toHaveClass("current");

  await page.keyboard.press("p");
  await page.keyboard.type("urgent");
  await page.keyboard.press("Enter");
  await expect(line(page, third).locator(".urgent")).toBeVisible();

  await page.keyboard.press("Enter");
  await expect(page.locator("h1")).toHaveText("Third");
  await expect(count(page)).toHaveText("2");
  await page.keyboard.press("j");
  await expect(page.locator("h1")).toHaveText("Second");
  await expect(count(page)).toHaveText("1");
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/\/inbox$/);
  await expect(line(page, first)).toHaveClass("current");
  await page.keyboard.press("u");
  await expect(page.getByText("No unread notifications.")).toBeVisible();
  await page.keyboard.press("k");
  await expect(line(page, second)).toHaveClass("current");
  await page.keyboard.press("u");
  await expect(unread(page).locator("li")).toHaveCount(1);
  await page.reload();
  await expect(unread(page).locator("li")).toHaveCount(1);
  await expect(count(page)).toHaveText("1");
});

test("a key marks everything as read, and another one takes that back", async ({ page }) => {
  await empty(page);
  const keys = [await issue("One"), await issue("Two")];
  for (const key of keys) await agent("comment", "create", key, "Which one, @ann?");
  await expect(count(page)).toHaveText("2");
  await expect(unread(page).locator("li.current")).toHaveCount(1);
  await page.keyboard.press("Shift+U");
  await expect(page.getByText("No unread notifications.")).toBeVisible();
  await page.keyboard.press("Control+z");
  await expect(page.getByText("Marked as unread.")).toBeVisible();
  await expect(unread(page).locator("li")).toHaveCount(2);
  await page.keyboard.press("u");
  await expect(unread(page).locator("li")).toHaveCount(1);
  await page.keyboard.press("Control+z");
  await expect(unread(page).locator("li")).toHaveCount(2);
});

test("an issue opens at the comment that waits, and not at its first one", async ({ page }) => {
  await empty(page);
  const key = await issue("A long trail");
  for (let n = 1; n <= 12; n++) await topos("comment", "create", key, `Night ${n}\n\nkilled\n\nagain`);
  await agent("comment", "create", key, "Which of the two, @ann?");
  await agent("comment", "create", key, "I go on with the first.");
  await expect(count(page)).toHaveText("1");
  await page.keyboard.press("Enter");
  const asked = page.locator(".comment", { hasText: "Which of the two" });
  await expect(asked).toBeInViewport({ ratio: 1 });
  await expect(page.locator(".comment.new")).toHaveCount(1);
  await expect(page.locator(".comment", { hasText: /^.*Night 1$/ })).not.toBeInViewport();
  await page.keyboard.press("s");
  await expect(page.getByRole("dialog", { name: "Change status" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("main")).toBeFocused();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("write a comment");
  await page.keyboard.press("Enter");
  await page.keyboard.type("The first");
  await expect(page.getByRole("textbox", { name: "New comment" })).toHaveValue("The first");
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".comment")).toHaveCount(15);
  await page.keyboard.press("j");
  await expect(page.getByText("No unread notifications.")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Enter");
  await expect(page.locator(".comment")).toHaveCount(15);
  await expect(page.locator(".comment.new")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "A long trail" })).toBeInViewport();
});

test("an issue that is only a title is read with one key, and a new title is news", async ({ page }) => {
  await empty(page);
  const key = await issue("Only a title");
  const mark = page.locator(".read-by");
  await page.goto(`/e2e/issue/${key}`);
  await expect(mark).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(mark).toContainText("Read by you");
  await expect(page.locator(".trail")).toContainText("marked read");
  expect(await topos("issue", "list", "read:yes")).toContain(key);
  await page.keyboard.press("v");
  await expect(mark).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(mark).toContainText("Read by you");
  await page.goto("/e2e/inbox");
  await agent("issue", "edit", key, "--title", "Another title");
  await expect(line(page, key)).toContainText("changed its title or description");
  await page.keyboard.press("Enter");
  await expect(mark).toContainText("Updated since Ann Okafor read");
  await expect(mark).not.toContainText("version");
});

test("an issue of hers that an agent trashes waits in the inbox, and comes back from there", async ({ page }) => {
  await empty(page);
  const made = await topos("issue", "create", "She wrote this", "--team", "ENG", "--new");
  const key = made.split(" ")[0];
  await agent("issue", "delete", key);
  await expect(line(page, key)).toContainText("agent of Ann Okafor moved it to the trash");
  await expect(line(page, key)).toContainText("She wrote this");
  await expect(line(page, key)).toContainText("(in trash)");
  await expect(count(page)).toHaveText("1");
  await expect(line(page, key)).toHaveClass("current");
  await page.keyboard.press("Enter");
  await expect(page.locator("main")).toContainText(`${key} is in trash`);
  await expect(count(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Restore" }).click();
  await expect(page.getByRole("heading", { level: 1 }).last()).toHaveText("She wrote this");
});

test("two people: a mark on a version, followers, and mail", async ({ page, browser }) => {
  const other = await dana(browser, page);
  const key = await issue("What the agent believes");
  await agent("issue", "edit", key, "--description", "It is the cache.", "--description-version", "1");
  await page.goto(`/e2e/issue/${key}`);
  await other.goto(`/e2e/issue/${key}`);
  await expect(page.locator(".read-by")).toHaveText("Mark read");
  await page.keyboard.press("v");
  await expect(page.locator(".read-by")).toContainText("Read by you");
  await expect(other.locator(".read-by")).toContainText("Read by Ann Okafor");
  await expect(other.locator(".trail")).toContainText("marked read");
  expect(await agent("issue", "view", key)).toContain("read by a person: ann, this text");
  await agent("issue", "edit", key, "--description", "It is the disk.", "--description-version", "2");
  for (const at of [page, other]) {
    await expect(at.locator(".read-by")).toHaveText("Updated since Ann Okafor read v2");
  }
  expect(await agent("issue", "view", key)).toContain("read by a person: ann, an earlier text");

  await other.keyboard.press("Shift+S");
  await expect(other.getByRole("button", { name: "Subscribers: Ann Okafor, Dana Reyes. Unsubscribe" })).toBeVisible();
  await other.goto("/e2e/issues");
  await topos("comment", "create", key, "It was the disk after all");
  await expect(count(other)).toHaveText("1");
  const about = async (text: string) => (await mails("dana@example.com")).filter((mail) => mail.includes(text)).length;
  await expect.poll(() => about("It was the disk after all")).toBe(1);

  // Polling for "By mail again" acts as a barrier proving "Not by mail" was not mailed while mail was off.
  const mail = other.getByLabel("Email unread inbox notifications");
  await other.goto("/e2e/settings/people");
  await mail.uncheck();
  await expect(page.locator(".read-by")).toBeVisible();
  await expect.poll(async () => JSON.parse(await topos("call", "get_user", "user=dana", "--json")).mail).toBe(false);
  await topos("comment", "create", key, "Not by mail");
  await expect(count(other)).toHaveText("1");
  await other.keyboard.press("Shift+I");
  await expect(line(other, key)).toContainText("Not by mail");
  await other.keyboard.press("Shift+U");
  await expect(other.getByText("No unread notifications.")).toBeVisible();
  await other.goto("/e2e/settings/people");
  await mail.check();
  await expect.poll(async () => JSON.parse(await topos("call", "get_user", "user=dana", "--json")).mail).toBe(true);
  await topos("comment", "create", key, "By mail again, @dana");
  await expect.poll(() => about("By mail again")).toBe(1);
  expect(await about("Not by mail")).toBe(0);
  await other.context().close();
});
