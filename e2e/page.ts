import { type Page, type Route, expect } from "@playwright/test";

/** The issues in the order in which the test made them. */
export const plain = "issues?group=none&sort=created";
export const active = "issues?filter=category:started,unstarted";

export async function open(page: Page, path = "issues") {
  await page.goto(path);
  await expect(page.locator(".issue").first()).toBeVisible();
}

/** The page of one issue, with its description. */
export async function openIssue(page: Page, key: string) {
  await page.goto(`issue/${key}`);
  await expect(page.locator("header .key")).toHaveText(key);
  await expect(page.locator(".description")).not.toContainText("Loading");
}

export const current = (page: Page) => page.locator(".issue.current");
/** `text` is the title or the key of the issue. */
export const row = (page: Page, text: string) => page.locator(".issue", { has: page.getByText(text, { exact: true }) });

/** The button that shows a field in the row of an issue. */
const cell = (page: Page, text: string, field: string) => row(page, text).locator(`button[id$="-field-${field}"]`);
export const status = (page: Page, text: string) => cell(page, text, "status");
export const priority = (page: Page, text: string) => cell(page, text, "priority");
export const assignee = (page: Page, text: string) => cell(page, text, "assignee");

/** Makes an issue of the list the current one, by the keys. */
export async function moveTo(page: Page, title: string) {
  await expect(row(page, title)).toBeVisible();
  const place = (await page.locator(".issue .title").allInnerTexts()).indexOf(title);
  await page.keyboard.press("Home");
  for (let step = 0; step < place; step++) await page.keyboard.press("j");
  await expect(current(page)).toContainText(title);
}

/** Opens a picker by its key and takes the first line for `words`. */
export async function pick(page: Page, key: string, words: string) {
  await page.keyboard.press(key);
  await page.keyboard.type(words);
  await page.keyboard.press("Enter");
}

export const palette = (page: Page) => page.getByRole("dialog", { name: /^Search/ });

/** Runs what the palette finds first for `words`. */
export async function find(page: Page, words: string, first = words) {
  await page.keyboard.press("Control+k");
  await page.keyboard.type(words);
  await expect(palette(page).getByRole("option").first()).toContainText(first);
  await page.keyboard.press("Enter");
  await expect(palette(page)).toHaveCount(0);
}

export const sidebar = (page: Page) => page.getByRole("navigation", { name: "Navigation" });
export const description = (page: Page) => page.getByRole("textbox", { name: "Description" });
/** The description as a reader sees it. */
export const drawn = (page: Page) => page.locator(".description .markdown");
export const newComment = (page: Page) => page.getByRole("textbox", { name: "New comment" });
export const field = (page: Page, name: string) => page.locator(`#field-${name}`);
/** The name of the issue or the project that is open. */
export const heading = (page: Page) => page.getByRole("heading", { level: 1 }).last();

/** Takes what the page tells of itself, for a test that counts each error of the console. */
export const quiet = (page: Page) => page.route("**/api/v1/telemetry", (route) => route.fulfill({ status: 204 }));

/** Answers a request as Topos does when it has a fault. */
export const fault = (route: Route) =>
  route.fulfill({
    status: 500,
    contentType: "application/problem+json",
    json: {
      type: "/problems/internal",
      title: "A fault in Topos",
      status: 500,
      detail: "It broke.",
      requestId: "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10",
    },
  });
