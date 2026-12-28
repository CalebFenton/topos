import { type Page, expect } from "@playwright/test";
import { mails, signIn } from "./sign-in";
import { test } from "./workspace";

const people = "settings/people";

async function invite(admin: Page, email: string, role = "Member") {
  await admin.goto(people);
  await admin.getByLabel("Email addresses").fill(email);
  await admin.getByLabel("Role", { exact: true }).selectOption(role);
  await admin.getByRole("button", { name: "Invite" }).click();
  await expect(admin.getByRole("cell", { name: email, exact: true })).toBeVisible();
}

const member = (page: Page, email: string) => page.locator("main section").first().getByRole("row", { name: email });

/** Signs in with the code of the mail, and joins the workspace of the invitation. */
async function join(page: Page, email: string, name: string) {
  await page.goto("/");
  await signIn(page, email);
  await page.getByLabel("Display name").fill(name);
  await page.getByRole("button", { name: "Join" }).click();
  await expect(page.getByText("No unread notifications.")).toBeVisible();
}

test("a person whom an admin invites joins, as a member without the tools of an admin", async ({ page, workspace }) => {
  const email = workspace.address("ben");
  await invite(page, email);
  expect((await mails(email))[0]).toContain("ann invites you to E2E");
  const ben = await workspace.visitor();
  await join(ben, email, "Ben Adler");
  await expect(member(page, email)).toContainText("Ben Adler");
  await expect(page.getByText("No pending invitations.")).toBeVisible();
  // Verify the session cookie is HttpOnly.
  expect(await ben.evaluate(() => document.cookie)).toBe("");

  await ben.goto(people);
  await expect(member(ben, workspace.email)).toContainText("Admin");
  await expect(ben.getByRole("button", { name: "Invite" })).toHaveCount(0);
  await expect(ben.getByRole("button", { name: "Remove" })).toHaveCount(0);
});

test("the last admin stays one, and the page shows it", async ({ page }) => {
  await page.goto(people);
  const role = page.getByLabel("Role for Ann Okafor");
  await role.selectOption("Member");
  await expect(page.locator(".failure")).toContainText("no admin");
  await expect(role).toHaveValue("Admin");
});

test("a person makes a token for an agent, and sees it once", async ({ page, workspace }) => {
  await page.goto("inbox");
  await page.getByRole("button", { name: "E2E" }).click();
  await page.getByRole("link", { name: "Tokens" }).click();
  await page.getByLabel("Name", { exact: true }).fill("codex@laptop");
  await page.getByRole("button", { name: "Create token" }).click();
  const secret = await page.locator(".secret").innerText();
  const made = page.getByRole("cell", { name: "codex@laptop", exact: true });
  await expect(made).toBeVisible();
  const headers = { Authorization: `Bearer ${secret}` };
  const answer = await page.request.post("/api/v1/issues", { headers, data: { team: "ENG", title: "Filed" } });
  expect((await answer.json()).createdBy).toMatchObject({ user: "ann", agent: true, client: "codex@laptop" });
  expect(await workspace.ann.titles("by:agent")).toEqual(["Filed"]);
  await page.reload();
  await expect(made).toBeVisible();
  await expect(page.locator("body")).not.toContainText(secret);
});

test("a token whose answer is lost is not asked for again", async ({ page }) => {
  await page.goto("settings/tokens");
  await page.getByLabel("Name", { exact: true }).fill("codex@laptop");
  let sent = 0;
  await page.route("**/api/v1/tokens", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    sent += 1;
    // Playwright's route.fetch() omits Sec-Fetch-Site, which the server's CSRF check requires.
    await route.fetch({ headers: { ...route.request().headers(), "sec-fetch-site": "same-origin" } });
    await route.abort();
  });
  await page.getByRole("button", { name: "Create token" }).click();
  await expect(page.locator(".failure")).toContainText("No answer from");
  expect(sent).toBe(1);
});

test("an address that nobody invited gets no further", async ({ workspace }) => {
  const eve = await workspace.visitor();
  await eve.goto("/");
  await eve.getByLabel("Email address").fill(workspace.address("eve"));
  await eve.getByRole("button", { name: "Send sign-in code" }).click();
  await expect(eve.getByText("we sent an 8-digit code")).toBeVisible();
  let tries = 0;
  eve.on("request", (request) => (tries += Number(request.url().endsWith("/sessions"))));
  await eve.getByLabel("Code").pressSequentially("1234 567");
  expect(tries).toBe(0);
  await eve.getByLabel("Code").press("8");
  await expect(eve.getByRole("alert")).toContainText("This code is wrong");
  await eve.getByRole("button", { name: "Sign in" }).click();
  await expect.poll(() => tries).toBe(2);
  await expect(eve.getByRole("alert")).toContainText("This code is wrong");
  await eve.goto("inbox");
  await expect(eve.getByLabel("Email address")).toBeVisible();
});

test("the open page of a removed member closes", async ({ page, workspace }) => {
  const dan = await workspace.join("dan", "Dan Roe");
  await dan.goto("inbox");
  await expect(dan.getByText("No unread notifications.")).toBeVisible();
  await page.goto(people);
  await page.getByRole("button", { name: "Remove Dan Roe" }).click();
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(member(page, workspace.address("dan"))).toHaveCount(0);
  await expect(dan.getByRole("alert")).toContainText("You are not in a workspace");
  await dan.getByRole("link", { name: "Back to workspaces" }).click();
  await expect(dan.getByRole("heading", { name: "No workspaces" })).toBeVisible();
  await dan.goto(people);
  await expect(dan.getByRole("alert")).toContainText("You are not in a workspace");
});

test("a person signs out, and in again at the address of a page", async ({ page, workspace }) => {
  await page.goto("inbox");
  await page.getByRole("button", { name: "E2E" }).click();
  await page.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(page.getByLabel("Email address")).toBeVisible();
  await page.goto(people);
  await signIn(page, workspace.email);
  await expect(member(page, workspace.email)).toContainText("Ann Okafor");
});

test("a person changes the name and the username, and hears of one that cannot be", async ({ page, workspace }) => {
  await page.goto(people);
  await page.getByLabel("Username").fill("ann.o");
  await page.keyboard.press("Enter");
  await expect(member(page, workspace.email)).toContainText("ann.o");
  await expect(page.locator(".save-state", { hasText: "Saved" })).toBeVisible();
  await page.getByLabel("Username").fill("Not a username");
  await page.keyboard.press("Enter");
  await expect(page.locator(".failure")).toBeVisible();
  // What was refused stays, to be corrected.
  await expect(page.getByLabel("Username")).toHaveValue("Not a username");
  expect(await workspace.ann.get("me")).toMatchObject({ user: "ann.o" });
});

test("a status name that is taken falls back to the one it had", async ({ page }) => {
  await page.goto("settings");
  const team = page.getByRole("region", { name: "Team Engineering" });
  await team.getByRole("textbox", { name: "Status name: In Review" }).fill("Checking");
  await page.keyboard.press("Enter");
  const checking = team.getByRole("textbox", { name: "Status name: Checking" });
  await expect(checking).toHaveValue("Checking");
  await checking.fill("Done");
  await checking.press("Enter");
  await expect(page.locator(".refusals")).toContainText("exists");
  await expect(checking).toHaveValue("Checking");
});

test("a person adds a label and deletes it", async ({ page, workspace }) => {
  await page.goto("settings");
  const added = page.getByRole("textbox", { name: "New label name" });
  await added.fill("flaky");
  await page.keyboard.press("Enter");
  const label = page.getByRole("textbox", { name: "Label name: flaky" });
  await expect(label).toBeVisible();
  await expect(added).toHaveValue("");
  await page.getByRole("button", { name: "Delete flaky" }).click();
  await page.getByRole("group").getByRole("button", { name: "Delete" }).click();
  await expect(label).toHaveCount(0);
  await expect.poll(async () => (await workspace.ann.get("labels")).items).toEqual([]);
});
