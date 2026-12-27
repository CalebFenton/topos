import { mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Page, expect } from "@playwright/test";
import { topos } from "./page";
import { test } from "./sign-in";

/** 2x2 red PNG. */
const png = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==",
  "base64",
);

const comments = (page: Page) => page.locator(".comment");
const list = (page: Page) => page.getByRole("region", { name: "Files" });
const box = (page: Page) => page.getByRole("textbox", { name: "New comment" });

async function put(name: string, bytes: string | Buffer) {
  const path = join(await mkdtemp(join(tmpdir(), "topos-e2e-")), name);
  await writeFile(path, bytes);
  return path;
}

async function create(title: string) {
  const answer = await topos("issue", "create", title, "--team", "ENG", "--new");
  return answer.match(/ENG-\d+/)![0];
}

async function openIssue(page: Page, key: string) {
  await page.goto(`/e2e/issue/${key}`);
  await expect(page.locator("header .key")).toHaveText(key);
  await expect(page.locator(".description")).not.toContainText("Loading");
}

const isDrawn = (page: Page, within: string) =>
  expect
    .poll(() =>
      page
        .locator(`${within} img`)
        .first()
        .evaluate((img: HTMLImageElement) => img.naturalWidth),
    )
    .toBe(2);

test("an agent's picture shows in its comment, and a key opens its log", async ({ page }) => {
  const key = await create("The page is empty");
  await openIssue(page, key);
  const log = await put("run.log", "line one\npanicked at main.rs:7\n");
  await topos("comment", "create", key, "It fails.", "--attach", await put("shot.png", png), "--attach", log);
  await expect(comments(page)).toContainText("It fails.");
  await isDrawn(page, ".comment");
  await expect(list(page).getByRole("link")).toHaveText(["shot.png", "run.log"]);

  await page.keyboard.press("o");
  await expect(page.getByRole("dialog", { name: "Open file" }).getByRole("option")).toHaveCount(2);
  const opened = page.waitForEvent("popup");
  await page.keyboard.type("run");
  await page.keyboard.press("Enter");
  const tab = await opened;
  await expect(tab.locator("body")).toContainText("panicked at main.rs:7");
  await expect(page.getByRole("dialog")).toHaveCount(0);

  // Direct navigation without an opener or Referer must still serve the file.
  const typed = await page.context().newPage();
  expect((await typed.goto(tab.url()))?.status()).toBe(200);
  await expect(typed.locator("body")).toContainText("panicked at main.rs:7");

  const { files } = JSON.parse(await topos("call", "get_issue_context", `issue=${key}`));
  await topos("call", "delete_file", `file=${files.find((file: { name: string }) => file.name === "shot.png").id}`);
  await expect(list(page).getByRole("link")).toHaveText(["run.log"]);
  await expect(comments(page)).toContainText("Image: shot.png");
  const activity = page.getByRole("region", { name: "Activity" });
  await expect(activity).toContainText("deleted file shot.png");
  // A page that opens now has seen the picture fail to load.
  await page.reload();
  await expect(comments(page)).toContainText("Image: shot.png");
  const gone = activity.getByRole("group", { name: "deleted file shot.png" });
  await gone.getByRole("button", { name: "Restore" }).click();
  await isDrawn(page, ".comment");
  await expect(activity).toContainText("restored file shot.png");
  await expect(list(page).getByRole("link")).toHaveText(["shot.png", "run.log"]);

  const other = await create("One log");
  await topos("comment", "create", other, "--attach", log);
  await openIssue(page, other);
  await expect(list(page).getByRole("link")).toHaveCount(1);
  const only = page.waitForEvent("popup");
  await page.keyboard.press("o");
  await expect((await only).locator("body")).toContainText("line one");
});

test("a person pastes, drops and chooses a file", async ({ page }) => {
  const key = await create("Written with pictures");
  await openIssue(page, key);
  await page.keyboard.press("m");
  await page.keyboard.type("Look: ");
  const give = (kind: "paste" | "drop", name: string) =>
    box(page).evaluate(
      (field, { kind, name, bytes }) => {
        const data = new DataTransfer();
        data.items.add(new File([Uint8Array.from(bytes)], name, { type: "image/png" }));
        const all = { bubbles: true, cancelable: true };
        field.dispatchEvent(
          kind === "paste"
            ? new ClipboardEvent("paste", { ...all, clipboardData: data })
            : new DragEvent("drop", { ...all, dataTransfer: data }),
        );
      },
      { kind, name, bytes: [...png] },
    );
  await give("paste", "image.png");
  await expect(box(page)).toHaveValue(/^Look: !\[image\.png\]\(\/files\/[0-9a-f-]{36}\)\n$/);
  await page.keyboard.press("Control+z");
  await expect(box(page)).not.toHaveValue(/files/);
  await page.keyboard.press("Control+y");
  await page.keyboard.type("and ");
  await give("drop", "dropped.png");
  await expect(box(page)).toHaveValue(/\nand !\[dropped\.png\]/);

  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("region", { name: "New comment" }).getByRole("button", { name: "Attach" }).click();
  await (await chooser).setFiles(await put("trace.txt", "a trace"));
  await expect(box(page)).toHaveValue(/\n\[trace\.txt\]/);
  await box(page).press("Control+Enter");
  await expect(comments(page).locator("img")).toHaveCount(2);
  await isDrawn(page, ".comment");
  await expect(list(page).getByRole("link")).toHaveText(["image.png", "dropped.png", "trace.txt"]);

  await list(page).getByRole("listitem").first().hover();
  await page.getByRole("button", { name: "Delete image.png" }).click();
  await page.getByRole("group").getByRole("button", { name: "Delete" }).click();
  await expect(list(page).getByRole("link")).toHaveCount(2);
  await expect(comments(page)).toContainText("Image: image.png");
  await page.reload();
  await expect(comments(page)).toContainText("Image: image.png");
  await expect(comments(page).locator("img")).toHaveCount(1);
});

test("a file over the limit is refused where the person writes", async ({ page }) => {
  await openIssue(page, await create("Too large"));
  await page.keyboard.press("m");
  await page.keyboard.type("Half a thought");
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("region", { name: "New comment" }).getByRole("button", { name: "Attach" }).click();
  await (await chooser).setFiles(await put("large.bin", Buffer.alloc(25_000_001)));
  await expect(page.locator(".text-box .failure")).toContainText("Could not attach large.bin");
  await expect(box(page)).toHaveValue("Half a thought");
});

test("a file with a script in it does not run", async ({ page, context }) => {
  const script = "document.title = 'hacked'; fetch('/api/v1/account')";
  // One file for each content type that opens in a tab; the server's tests
  // cover which type each hostile file gets.
  const files = {
    "page.html": `<!doctype html><script>${script}</script><h1>Hello</h1>`,
    "both.html": Buffer.concat([png, Buffer.from(`<script>${script}</script>`)]),
  };
  const key = await create("Hostile files");
  const paths = await Promise.all(Object.entries(files).map(([name, bytes]) => put(name, bytes)));
  await topos("comment", "create", key, ...paths.flatMap((path) => ["--attach", path]));
  const asked: string[] = [];
  await openIssue(page, key);
  await expect(list(page).getByRole("link")).toHaveCount(2);
  context.on("request", (request) => asked.push(request.url()));
  for (const name of Object.keys(files)) {
    const opened = page.waitForEvent("popup");
    await list(page).getByRole("link", { name, exact: true }).click();
    const tab = await opened;
    await tab.waitForLoadState();
    expect(await tab.evaluate(() => document.contentType), name).toMatch(/^(text\/plain|image\/png)$/);
    expect(await tab.title(), name).not.toBe("hacked");
    // Opaque origin isolates file responses from session cookies and storage.
    expect(await tab.evaluate(() => window.origin), name).toBe("null");
    await tab.close();
  }
  expect(asked.filter((url) => url.endsWith("/account"))).toEqual([]);
  // Opaque origin also blocks same-origin access when framed.
  const [first] = await list(page)
    .getByRole("link")
    .evaluateAll((all) => all.map((a) => (a as HTMLAnchorElement).href));
  const framed = await page.evaluate(async (src) => {
    const frame = document.createElement("iframe");
    frame.src = src;
    document.body.append(frame);
    await new Promise((done) => (frame.onload = done));
    return frame.contentDocument === null;
  }, first);
  expect(framed).toBe(true);
});
