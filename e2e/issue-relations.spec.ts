import { type Page, expect } from "@playwright/test";
import { drawn, field, heading, openIssue } from "./page";
import { test } from "./workspace";

/** Runs a command of the palette that asks for another issue, and takes the first one for `other`. */
async function relate(page: Page, command: string, other: string) {
  await page.keyboard.press("Control+k");
  await page.keyboard.type(command);
  await page.keyboard.press("Enter");
  await page.keyboard.type(other);
  await expect(page.getByRole("option").first()).toContainText(other);
  await page.keyboard.press("Enter");
}

test("a person toggles several labels in one visit to the picker", async ({ page, workspace }) => {
  for (const name of ["web", "slow"]) await workspace.ann.post("labels", { name });
  const key = await workspace.ann.issue("Labeled");
  await openIssue(page, key);
  await page.keyboard.press("l");
  await page.keyboard.press("Enter");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  await expect(field(page, "labels")).toHaveText(/slow\s*web/);
  await expect.poll(async () => (await workspace.ann.read(key)).labels).toEqual(["slow", "web"]);
});

test("an issue that waits for another shows on both, and not the other way round", async ({ page, workspace }) => {
  const [waits, first] = await workspace.ann.issues({ title: "Waits" }, { title: "In the way" });
  await openIssue(page, waits);
  await relate(page, "blocked by", "In the way");
  await expect(page.getByRole("region", { name: "Blocked by" })).toContainText(first);
  await openIssue(page, first);
  await expect(page.getByRole("region", { name: "Blocks" })).toContainText(waits);

  await relate(page, "blocked by", "Waits");
  await expect(page.locator(".refusals")).toContainText(`Could not update ${first}:`);
  await page.keyboard.press("Escape");
  await expect(page.locator(".refusals")).toBeEmpty();
  expect(await workspace.ann.read(waits)).toMatchObject({ blockedBy: [first], blocks: [] });
});

test("a link takes a web address and no script", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("Linked");
  await openIssue(page, key);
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
  const { items } = await workspace.ann.get(`issues/${key}/links`);
  expect(items).toMatchObject([{ url: "https://github.com/acme/api/pull/7" }]);
});

test.describe("a merge", () => {
  const question = (page: Page) => page.getByRole("dialog", { name: /^Merge ENG-1 into ENG-2$/ });

  test("asks first, and Cancel changes nothing", async ({ page, workspace }) => {
    await workspace.ann.issues({ title: "The one that goes" }, { title: "The one that stays" });
    await openIssue(page, "ENG-1");
    await relate(page, "merge", "The one that stays");
    await expect(question(page)).toContainText("version history move to ENG-2");
    await expect(question(page).getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(question(page)).toBeHidden();
    await expect(heading(page)).toHaveText("The one that goes");
    expect(await workspace.ann.titles("")).toHaveLength(2);
  });

  test("moves every text to the issue that stays, where a person can put it back", async ({ page, workspace }) => {
    await workspace.ann.issues({ title: "The one that goes", description: "First." }, { title: "The one that stays" });
    await workspace.agent.edit("ENG-1", { description: "Second.", descriptionVersion: 1 });
    await workspace.agent.edit("ENG-1", { description: "Third.", descriptionVersion: 2 });
    await openIssue(page, "ENG-1");
    await relate(page, "merge", "The one that stays");
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/issue\/ENG-2$/);
    await expect(page.locator(".comment")).toContainText("Third.");
    const activity = page.locator(".trail");
    await expect(activity).toContainText("merged ENG-1");
    await expect(activity).toContainText("created issue (ENG-1)");

    await page.getByRole("button", { name: "Version history" }).click();
    await page.getByRole("button", { name: "ENG-1, version 2" }).click();
    await expect(page.locator(".versions .markdown")).toHaveText("Second.");
    await page.getByRole("button", { name: "Restore version" }).click();
    await expect(drawn(page)).toHaveText("Second.");
  });
});
