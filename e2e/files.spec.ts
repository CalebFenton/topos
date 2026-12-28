import { mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Page, expect } from "@playwright/test";
import { newComment as box, openIssue } from "./page";
import { type Workspace, test } from "./workspace";

/** 2x2 red PNG. */
const png = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==",
  "base64",
);

const comments = (page: Page) => page.locator(".comment");
const list = (page: Page) => page.getByRole("region", { name: "Files" });

/** Puts a file on the disk, for a file dialog. */
async function put(name: string, bytes: string | Buffer) {
  const path = join(await mkdtemp(join(tmpdir(), "topos-e2e-")), name);
  await writeFile(path, bytes);
  return path;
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

/** Attaches files to an issue, in a comment of the agent. */
async function attach({ agent }: Workspace, key: string, files: Record<string, string | Buffer>) {
  const shown = [];
  for (const [name, bytes] of Object.entries(files)) shown.push(await agent.file(name, bytes));
  await agent.comment(key, `It fails.\n\n${shown.join("\n")}`);
}

const log = "line one\npanicked at main.rs:7\n";

test("a key opens a file of the issue, and asks which one of several", async ({ page, workspace }) => {
  const [several, one] = await workspace.ann.issues({ title: "Two files" }, { title: "One log" });
  await attach(workspace, several, { "shot.png": png, "run.log": log });
  await attach(workspace, one, { "run.log": log });
  await openIssue(page, several);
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

  await openIssue(page, one);
  const only = page.waitForEvent("popup");
  await page.keyboard.press("o");
  await expect((await only).locator("body")).toContainText("line one");
});

test("a picture that an agent deletes leaves its name, and comes back", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("The page is empty");
  await openIssue(page, key);
  await attach(workspace, key, { "shot.png": png });
  await isDrawn(page, ".comment");
  const { files } = await workspace.ann.get(`issues/${key}/context`);
  await workspace.agent.delete(`files/${files[0].id}`);
  await expect(comments(page)).toContainText("Image: shot.png");
  const activity = page.getByRole("region", { name: "Activity" });
  const gone = activity.getByRole("group", { name: "deleted file shot.png" });
  await expect(gone).toBeVisible();
  // A page that opens now has seen the picture fail to load.
  await page.reload();
  await expect(comments(page)).toContainText("Image: shot.png");
  await gone.getByRole("button", { name: "Restore" }).click();
  await isDrawn(page, ".comment");
  await expect(activity).toContainText("restored file shot.png");
  await expect(list(page).getByRole("link")).toHaveText(["shot.png"]);
});

test.describe("a person who writes a comment", () => {
  /** Lets go of a picture over the box, or pastes it. No key does that without a desktop. */
  const give = (page: Page, kind: "paste" | "drop", name: string) =>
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
  const choose = async (page: Page, path: string) => {
    const chooser = page.waitForEvent("filechooser");
    await page.getByRole("region", { name: "New comment" }).getByRole("button", { name: "Attach" }).click();
    await (await chooser).setFiles(path);
  };

  test("pastes a picture into the text, and takes it back", async ({ page, workspace }) => {
    await openIssue(page, await workspace.ann.issue("Pasted"));
    await page.keyboard.press("m");
    await page.keyboard.type("Look: ");
    await give(page, "paste", "image.png");
    await expect(box(page)).toHaveValue(/^Look: !\[image\.png\]\(\/files\/[0-9a-f-]{36}\)\n$/);
    await page.keyboard.press("Control+z");
    await expect(box(page)).not.toHaveValue(/files/);
  });

  test("drops a picture and chooses a file", async ({ page, workspace }) => {
    await openIssue(page, await workspace.ann.issue("Dropped"));
    await page.keyboard.press("m");
    await page.keyboard.type("And ");
    await give(page, "drop", "dropped.png");
    await expect(box(page)).toHaveValue(/^And !\[dropped\.png\]/);
    await choose(page, await put("trace.txt", "a trace"));
    await expect(box(page)).toHaveValue(/\n\[trace\.txt\]/);
    await box(page).press("Control+Enter");
    await isDrawn(page, ".comment");
    await expect(list(page).getByRole("link")).toHaveText(["dropped.png", "trace.txt"]);
  });

  test("hears that a file is over the limit, and keeps the words", async ({ page, workspace }) => {
    await openIssue(page, await workspace.ann.issue("Too large"));
    await page.keyboard.press("m");
    await page.keyboard.type("Half a thought");
    await choose(page, await put("large.bin", Buffer.alloc(25_000_001)));
    await expect(page.locator(".text-box .failure")).toContainText("Could not attach large.bin");
    await expect(box(page)).toHaveValue("Half a thought");
  });
});

test("a person deletes a file, and the text keeps its name", async ({ page, workspace }) => {
  const key = await workspace.ann.issue("With a picture");
  await attach(workspace, key, { "image.png": png, "run.log": log });
  await openIssue(page, key);
  await isDrawn(page, ".comment");
  await list(page).getByRole("listitem").first().hover();
  await page.getByRole("button", { name: "Delete image.png" }).click();
  await page.getByRole("group").getByRole("button", { name: "Delete" }).click();
  await expect(list(page).getByRole("link")).toHaveText(["run.log"]);
  await expect(comments(page)).toContainText("Image: image.png");
  await page.reload();
  await expect(comments(page)).toContainText("Image: image.png");
  await expect(comments(page).locator("img")).toHaveCount(0);
});

test("a file with a script in it does not run", async ({ page, context, workspace }) => {
  const script = "document.title = 'hacked'; fetch('/api/v1/account')";
  // One file for each content type that opens in a tab; the server's tests
  // cover which type each hostile file gets.
  const files = {
    "page.html": `<!doctype html><script>${script}</script><h1>Hello</h1>`,
    "both.html": Buffer.concat([png, Buffer.from(`<script>${script}</script>`)]),
  };
  const key = await workspace.ann.issue("Hostile files");
  await attach(workspace, key, files);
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
