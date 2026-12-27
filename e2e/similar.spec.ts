import { type Page, expect } from "@playwright/test";
import { active, current, open, row, topos } from "./page";
import { test } from "./sign-in";

async function create(title: string, ...fields: string[]) {
  const answer = await topos("issue", "create", title, "--team", "ENG", "--new", ...fields);
  return answer.match(/ENG-\d+/)![0];
}

/** Waits until the model has read `key`, some time after a write. `words` are not all in the issue. */
async function readByModel(key: string, words: string) {
  await expect.poll(() => topos("search", words), { timeout: 60_000 }).toContain(key);
}

/** An issue whose last comment but one says `words`, far below the first screen. */
async function discussed(title: string, words: string) {
  const key = await create(title);
  const filler = "One line\n\nand another\n\nand a third";
  for (let n = 1; n <= 8; n++) await topos("comment", "create", key, `${filler} ${n}`);
  await topos("comment", "create", key, words);
  await topos("comment", "create", key, filler);
  return key;
}

const similar = (page: Page) => page.getByRole("region", { name: "Similar issues" });
const dialog = (page: Page) => page.getByRole("dialog", { name: "New issue" });
const title = (page: Page) => dialog(page).getByRole("textbox", { name: "Title" });
const description = (page: Page) => dialog(page).getByRole("textbox", { name: "Description" });
const option = (page: Page, key: string) => page.getByRole("option").filter({ hasText: key });
const filter = (page: Page) => page.getByRole("combobox", { name: "Filter" });

test("a draft shows the issue that says the same, and is there after a look at it", async ({ page }) => {
  const key = await create(
    "Login link expires too early",
    "--description",
    "The link in the email is dead after one minute.",
  );
  await readByModel(key, "sign-in mail stops working too soon");
  await open(page, active);
  await page.keyboard.press("c");
  await page.keyboard.type("Si");
  await expect(similar(page)).toHaveCount(0);
  await page.keyboard.type("gn-in mail stops working too soon");
  await expect(similar(page).getByRole("link", { name: key })).toBeVisible();
  // The issues stand between the two boxes, and Tab passes them.
  await expect(title(page)).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(description(page)).toBeFocused();
  await page.keyboard.type("Seen twice today.");

  await similar(page).getByRole("link", { name: key }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(page).toHaveURL(new RegExp(`/issue/${key}$`));
  await page.keyboard.press("c");
  await expect(title(page)).toHaveValue("Sign-in mail stops working too soon");
  await expect(description(page)).toHaveValue("Seen twice today.");
  await expect(similar(page).last()).toContainText(key);
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".message a")).toBeFocused();
});

test("an issue offers what is similar, and one click ties the two", async ({ page }) => {
  const key = await create("The printer jams on thick paper");
  const same = await create("Thick paper gets stuck in the printer");
  const other = await create("Heavy paper blocks the printer tray");
  const child = await create("Printer paper jam sensor", "--parent", key);
  const near = () => topos("issue", "similar", key);
  for (const issue of [same, other, child]) await expect.poll(near, { timeout: 60_000 }).toContain(issue);
  await page.goto(`/e2e/issue/${key}`);
  await expect(similar(page)).toContainText(same);
  await expect(similar(page)).toContainText(other);
  await expect(similar(page)).not.toContainText(child);
  await expect(similar(page).getByRole("link", { name: key, exact: true })).toHaveCount(0);

  const line = (issue: string) => similar(page).getByRole("listitem").filter({ hasText: issue });
  await line(same).getByRole("button", { name: "Related" }).click();
  await expect(page.getByRole("region", { name: "Related" })).toContainText(same);
  await expect(line(same)).toHaveCount(0);

  await line(other).getByRole("button", { name: "Merge…" }).click();
  const question = page.getByRole("dialog", { name: `Merge ${key} into ${other}` });
  await question.getByRole("button", { name: "Cancel" }).click();
  await line(other).getByRole("button", { name: "Duplicate" }).click();
  await expect(page.getByRole("region", { name: "Duplicate of" })).toContainText(other);
  await expect(line(other)).toHaveCount(0);
  await expect(page.locator("#field-status")).toHaveText("Canceled");
});

test("the palette shows similar issues below a command, and leads to the comment that matched", async ({ page }) => {
  const near = await create("Deleted items never leave the bin");
  await readByModel(near, "trash");
  const words = "The altimeter drifts in the cold.";
  const key = await discussed("Readings are wrong", words);
  await open(page, active);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("trash");
  await expect(option(page, near)).toContainText("Similar");
  await expect(page.getByRole("option").first()).not.toContainText("Similar");
  await expect(page.getByRole("option").first()).toHaveText(/trash/i);

  await page.getByRole("combobox").last().fill("altimeter");
  await expect(option(page, key)).toContainText(`Comment: ${words}`);
  await option(page, key).click();
  const comment = page.locator(".comment", { hasText: words });
  await expect(comment).toBeInViewport({ ratio: 1 });
  const id = await comment.getAttribute("id");
  await expect(page).toHaveURL(new RegExp(`/issue/${key}#${id}$`));
  await expect(page.locator(".comment.new")).toHaveCount(1);
  await expect(page.locator(".comment").first()).not.toBeInViewport();
  await page.reload();
  await expect(comment).toBeInViewport({ ratio: 1 });

  // On the page of the issue itself, too.
  await page.getByRole("main").evaluate((main) => main.scrollTo(0, 0));
  await expect(comment).not.toBeInViewport();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("third 7");
  await option(page, key).click();
  await expect(page.locator(".comment", { hasText: "third 7" })).toBeInViewport({ ratio: 1 });
});

test("the words of a filter find what no title says", async ({ page }) => {
  const words = "The gyroscope wobbles at night.";
  const key = await discussed("Bearings are off", words);
  await open(page, "/e2e/issues?group=none");
  await filter(page).fill("gyroscope wobbles");
  await expect(page.locator(".heading h2")).toHaveText("Related & text matches");
  await expect(row(page, key)).toContainText(`Comment: ${words}`);
  await expect(page.getByText("No matching issues.")).toHaveCount(0);
  // The count and a selection of all are of what the filter itself matches.
  await expect(page.locator("header .count")).toHaveText("0");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Control+a");
  await expect(page.locator(".selected")).toHaveCount(0);

  await page.keyboard.press("j");
  await expect(current(page)).toContainText(key);
  await page.keyboard.press("Enter");
  await expect(page.locator(".comment", { hasText: words })).toBeInViewport({ ratio: 1 });
  await page.keyboard.press("Escape");
  await expect(current(page)).toContainText(key);

  // The rest of the filter holds for these too, and quotes ask for the words alone.
  await filter(page).fill("gyroscope wobbles -team:ENG");
  await page.keyboard.press("Enter");
  await expect(page.getByText("No matching issues.")).toBeVisible();
  await filter(page).fill('"gyroscope wobbles"');
  await expect(page.locator(".issue")).toHaveCount(1);
  await topos("issue", "edit", key, "--title", "The gyroscope wobbles");
  await expect(page.locator(".heading")).toHaveCount(0);
  await expect(page.locator("header .count")).toHaveText("1");
});
