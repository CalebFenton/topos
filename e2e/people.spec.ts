import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { type Browser, type Page, expect } from "@playwright/test";
import { caller, mails, signIn, test } from "./sign-in";

const people = "/e2e/settings/people";

async function visitor(browser: Browser, path = "/") {
  const context = await browser.newContext({ extraHTTPHeaders: caller() });
  const page = await context.newPage();
  await page.goto(path);
  return page;
}

async function invite(admin: Page, email: string, role = "Member") {
  await admin.goto(people);
  await admin.getByLabel("Email addresses").fill(email);
  await admin.getByLabel("Role", { exact: true }).selectOption(role);
  await admin.getByRole("button", { name: "Invite" }).click();
  await expect(admin.getByRole("cell", { name: email, exact: true })).toBeVisible();
}

const member = (page: Page, email: string) => page.locator("main section").first().getByRole("row", { name: email });

test("an invited person joins and gives an agent a token", async ({ page, browser }) => {
  await invite(page, "ben@example.com");
  expect((await mails("ben@example.com"))[0]).toContain("ann invites you to E2E");

  const role = page.getByLabel("Role for Ann Okafor");
  await role.selectOption("Member");
  await expect(page.locator(".failure")).toContainText("no admin");
  await expect(role).toHaveValue("Admin");

  const ben = await visitor(browser);
  await signIn(ben, "ben@example.com");
  await ben.getByLabel("Display name").fill("Ben Adler");
  await ben.getByRole("button", { name: "Join" }).click();
  await expect(ben.getByText("No unread notifications.")).toBeVisible();
  await expect(member(page, "ben@example.com")).toContainText("Ben Adler");
  await expect(page.getByText("No pending invitations.")).toBeVisible();

  await ben.getByRole("button", { name: "E2E" }).click();
  await ben.getByRole("link", { name: "Tokens" }).click();
  await ben.getByLabel("Name", { exact: true }).fill("codex@laptop");
  await ben.getByRole("button", { name: "Create token" }).click();
  const secret = await ben.locator(".secret").innerText();
  await expect(ben.getByRole("cell", { name: "codex@laptop", exact: true })).toBeVisible();
  const env = { ...process.env, TOPOS_TOKEN: secret };
  const me = await promisify(execFile)(process.env.TOPOS_CLI!, ["auth", "status"], { env });
  expect(me.stdout).toContain("user: ben (member)\nworkspace: e2e\n");
  expect(me.stdout).toContain("\ntoken: codex@laptop  agent\n");
  await ben.reload();
  await expect(ben.getByRole("cell", { name: "codex@laptop", exact: true })).toBeVisible();
  await expect(ben.locator("body")).not.toContainText(secret);

  await ben.goto(people);
  await expect(member(ben, "ann@example.com")).toContainText("Admin");
  await expect(ben.getByRole("button", { name: "Invite" })).toHaveCount(0);
  await expect(ben.getByRole("button", { name: "Remove" })).toHaveCount(0);
  await ben.context().close();
});

test("an address that nobody invited gets no mail and no further", async ({ browser }) => {
  const eve = await visitor(browser);
  await eve.getByLabel("Email address").fill("eve@example.com");
  await eve.getByRole("button", { name: "Send sign-in code" }).click();
  await expect(eve.getByText("we sent an 8-digit code")).toBeVisible();
  let tries = 0;
  eve.on("request", (request) => (tries += Number(request.url().endsWith("/auth/sign-in"))));
  await eve.getByLabel("Code").pressSequentially("1234 567");
  expect(tries).toBe(0);
  await eve.getByLabel("Code").press("8");
  await expect(eve.getByRole("alert")).toContainText("This code is wrong");
  await eve.getByRole("button", { name: "Sign in" }).click();
  await expect.poll(() => tries).toBe(2);
  await expect(eve.getByRole("alert")).toContainText("This code is wrong");
  expect(await mails("eve@example.com")).toEqual([]);
  await eve.goto("/e2e");
  await expect(eve.getByLabel("Email address")).toBeVisible();
  await eve.context().close();
});

test("a removed member's open page closes, and so does the cookie", async ({ page, browser }) => {
  await invite(page, "dan@example.com", "Admin");
  const dan = await visitor(browser);
  await signIn(dan, "dan@example.com");
  await dan.getByLabel("Display name").fill("Dan Roe");
  await dan.getByRole("button", { name: "Join" }).click();
  await expect(dan.getByText("No unread notifications.")).toBeVisible();

  await page.getByRole("button", { name: "Remove Dan Roe" }).click();
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(member(page, "dan@example.com")).toHaveCount(0);
  await expect(dan.getByRole("alert")).toContainText("You are not in a workspace");
  await dan.getByRole("link", { name: "Back to workspaces" }).click();
  await expect(dan.getByRole("heading", { name: "No workspaces" })).toBeVisible();
  await dan.goto(people);
  await expect(dan.getByRole("alert")).toContainText("You are not in a workspace");
  await dan.context().close();
});

test("a person signs in at a deep address and out again", async ({ page, browser }) => {
  await invite(page, "fay@example.com");
  const fay = await visitor(browser, people);
  await signIn(fay, "fay@example.com");
  await expect(fay.getByRole("alert")).toContainText("You are not in a workspace");
  await fay.goto("/");
  await fay.getByLabel("Display name").fill("Fay");
  await fay.getByRole("button", { name: "Join" }).click();
  await expect(fay.getByText("No unread notifications.")).toBeVisible();
  // Verify the session cookie is HttpOnly.
  expect(await fay.evaluate(() => document.cookie)).toBe("");
  await fay.goto(people);
  await fay.getByLabel("Username").fill("fay.w");
  await fay.keyboard.press("Enter");
  await expect(member(fay, "fay@example.com")).toContainText("fay.w");
  await fay.getByRole("button", { name: "E2E" }).click();
  await fay.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(fay.getByLabel("Email address")).toBeVisible();
  await fay.goto("/e2e");
  await signIn(fay, "fay@example.com");
  await expect(fay.getByText("No unread notifications.")).toBeVisible();
  await expect(fay).toHaveURL(/\/e2e/);
  await fay.context().close();
});

test("a person changes a status, a label and a team in the settings", async ({ page }) => {
  await page.goto("/e2e/settings");
  const team = page.getByRole("region", { name: "Team Engineering" });
  const name = team.getByRole("textbox", { name: "Status name: In Review" });
  await name.fill("Checking");
  await name.press("Enter");
  await expect(team.getByRole("textbox", { name: "Status name: Checking" })).toBeVisible();
  const checking = team.getByRole("textbox", { name: "Status name: Checking" });
  await checking.fill("Done");
  await checking.press("Enter");
  await expect(page.locator(".refusals")).toContainText("exists");
  await expect(checking).toHaveValue("Checking");
  await checking.fill("In Review");
  await checking.press("Enter");
  await expect(name).toBeVisible();

  await page.getByRole("textbox", { name: "New label name" }).fill("flaky");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("textbox", { name: "Label name: flaky" })).toBeVisible();
  await page.getByRole("button", { name: "Delete flaky" }).click();
  await page.getByRole("group").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("textbox", { name: "Label name: flaky" })).toHaveCount(0);
});
