// Captures screenshots of each screen into LOOK_DIR (not an automated test): light, dark, and at the
// width of a phone. Run `TOPOS_URL=… TOPOS_CLI=… LOOK_DIR=… node look.ts` with the tokens that
// `e2e/run` exports, against its workspace and ../target/e2e/server.log.
import { type Page, chromium } from "@playwright/test";
import { agent, topos } from "./page.ts";
import { signedIn } from "./sign-in.ts";

const dir = process.env.LOOK_DIR!;
const browser = await chromium.launch();
const problems: string[] = [];

/** Issues with more on them than a title. Returns the key of the one with the most. */
async function seedProject(name: string) {
  for (const label of ["bug", "search", "customer request"]) {
    await topos("call", "create_label", `name=${label}`).catch(() => "it is there from the last run");
  }
  await topos(
    "project",
    "create",
    name,
    "--team",
    "ENG",
    "--status",
    "started",
    "--lead",
    "ann",
    "--description",
    "People wait **too long** for a result.\n\n- Under 100 ms\n- For 100,000 issues",
  );
  await topos("milestone", "create", name, "First users", "--target", "2027-02-01");
  await topos("milestone", "create", name, "Everyone");
}

async function fill() {
  const name = `Faster search ${Date.now() % 1000}`;
  await seedProject(name);
  const text = `The index is rebuilt on each write, so a search waits for it.

## What to do

- [x] Measure where the time goes
- [ ] Write the index beside the transaction
- [ ] Remove the \`rebuild\` call from \`store/search.rs\`

| Issues | Now | Goal |
|---|---|---|
| 1,000 | 40 ms | 10 ms |
| 100,000 | 1.9 s | 100 ms |

See ENG-3, and ask @ann about the numbers.`;
  const made = await agent(
    "issue",
    "create",
    "Search waits for the index to be rebuilt after each write of an issue",
    "--team",
    "ENG",
    "--status",
    "In Progress",
    "--priority",
    "high",
    "--assignee",
    "ann",
    "--project",
    name,
    "--label",
    "bug",
    "--label",
    "search",
    "--description",
    text,
    "--new",
  );
  const key = made.match(/ENG-\d+/)![0];
  await topos("comment", "create", key, "The rebuild takes 1.8 of the 1.9 seconds.");
  await agent("comment", "create", key, "I moved it out of the transaction. Which limit do you want, @ann?");
  await topos(
    "issue",
    "create",
    "Remember the last searches of a person on every device that this person uses",
    "--team",
    "ENG",
    "--status",
    "Todo",
    "--assignee",
    "ann",
    "--label",
    "customer request",
    "--new",
  );
  await agent(
    "issue",
    "create",
    "Rename the search index columns",
    "--team",
    "ENG",
    "--status",
    "In Review",
    "--priority",
    "low",
    "--new",
  );
  return { key, name };
}

type Look = { colorScheme: "light" | "dark"; width: number; height: number };

async function visit(
  name: string,
  { colorScheme, width, height }: Look,
  look: (page: Page, shot: (name: string) => Promise<void>, keys: (...all: string[]) => Promise<void>) => Promise<void>,
) {
  const context = await browser.newContext({
    baseURL: process.env.TOPOS_URL,
    colorScheme,
    viewport: { width, height },
  });
  await signedIn(context, "ann@example.com");
  const page = await context.newPage();
  page.on("console", (message) => message.type() === "error" && problems.push(message.text()));
  page.on("response", (answer) => answer.status() >= 400 && problems.push(`${answer.status()} ${answer.url()}`));
  let shots = 0;
  const shot = async (what: string) => {
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${dir}/${name}-${String(++shots).padStart(2, "0")}-${what}.png` });
  };
  const keys = async (...all: string[]) => {
    for (const key of all) await page.keyboard.press(key);
  };
  await look(page, shot, keys);
  await context.close();
}

const { key, name } = await fill();
const signIn = await browser.newPage({ baseURL: process.env.TOPOS_URL, viewport: { width: 1280, height: 800 } });
await signIn.goto("/");
await signIn.getByLabel("Email address").waitFor();
await signIn.waitForTimeout(300);
await signIn.screenshot({ path: `${dir}/sign-in.png` });

for (const colorScheme of ["light", "dark"] as const) {
  await visit(colorScheme, { colorScheme, width: 1280, height: 800 }, async (page, shot, keys) => {
    await page.goto("/e2e/inbox");
    await page.locator(".inbox li").first().waitFor();
    await shot("inbox");
    await page.goto("/e2e/issues");
    await page.locator(".issue").first().waitFor();
    await keys("j", "j");
    await shot("list");
    await keys("a");
    await shot("assignee-picker");
    await keys("Escape", "Control+k");
    await shot("palette");
    await page.keyboard.type("create an issue");
    await shot("palette-found");
    await keys("Escape", "x", "j", "x");
    await shot("selected");
    await keys("Escape", "Control+Backspace");
    await shot("undo");
    await page.locator(".said button").click();
    await page.getByRole("button", { name: "Display" }).click();
    await shot("display");
    await keys("Escape");
    await page.goto(`/e2e/issue/${key}`);
    await page.locator(".comment").nth(1).waitFor();
    await shot("issue");
    await page.locator(".live-text p").first().click();
    await shot("issue-writing");
    await keys("Escape", "m");
    await page.keyboard.type("A comment with `code`.");
    await shot("comment-box");
    await keys("Control+a", "Backspace", "Escape", "c");
    await page.keyboard.type("A new issue");
    await shot("create");
    await page.getByRole("button", { name: "Discard" }).click();
    await page.goto("/e2e/issues?layout=board&filter=");
    await page.locator(".card").first().waitFor();
    await keys("j", "l");
    await keys("Escape");
    await shot("board");
    await page.locator("#sidebar").getByRole("link", { name: "All projects" }).click();
    await shot("projects");
    await page.locator(".item a", { hasText: name }).click();
    await page.getByRole("region", { name: "Milestones" }).waitFor();
    await shot("project");
    for (const tab of ["", "/people", "/tokens", "/integrations"]) {
      await page.goto(`/e2e/settings${tab}`);
      await page.locator(".settings h2").first().waitFor();
      await shot(`settings${tab.replace("/", "-")}`);
    }
    await page.getByRole("button", { name: "Preferences" }).click();
    await shot("settings-preferences");
    await page.getByRole("button", { name: "E2E" }).click();
    await shot("workspace-menu");
  });
}

await visit("phone", { colorScheme: "light", width: 375, height: 700 }, async (page, shot) => {
  await page.goto("/e2e/issues");
  await page.locator(".issue").first().waitFor();
  await shot("list");
  await page.getByRole("button", { name: "Menu" }).click();
  await shot("sidebar");
  await page.goto("/e2e/inbox");
  await page.locator(".inbox li").first().waitFor();
  await shot("inbox");
  await page.goto(`/e2e/issue/${key}`);
  await page.locator(".comment").nth(1).waitFor();
  await shot("issue");
  await page.locator(".trail").scrollIntoViewIfNeeded();
  await shot("issue-activity");
  await page.goto("/e2e/settings");
  await page.locator(".settings h2").first().waitFor();
  await shot("settings");
  await page.goto("/e2e/settings/people");
  await page.locator(".settings table").waitFor();
  await shot("settings-people");
});
await browser.close();
if (problems.length) console.log(`The console and the network had problems:\n${problems.join("\n")}`);
