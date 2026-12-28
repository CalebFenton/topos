// Saves a picture of each screen in LOOK_DIR, for a person or an agent to look at: light, dark, and
// at the width of a phone. It tests nothing. Run it with `e2e/run look`.
import { type Page } from "@playwright/test";
import { field, open, openIssue } from "./page";
import { type Workspace, test } from "./workspace";

const project = "Faster search";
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

/** Issues in every status, and one with more on it than a title. Returns the key of that one. */
async function fill({ ann, agent }: Workspace) {
  for (const name of ["bug", "search", "customer request"]) await ann.post("labels", { name });
  await ann.post("projects", {
    name: project,
    teams: ["ENG"],
    status: "started",
    lead: "ann",
    description: "People wait **too long** for a result.\n\n- Under 100 ms\n- For 100,000 issues",
  });
  await ann.post(`projects/${project}/milestones`, { name: "First users", targetDate: "2027-02-01" });
  await ann.post(`projects/${project}/milestones`, { name: "Everyone" });
  const statuses = ["Todo", "In Progress", "In Review", "Backlog", "Done", "Canceled"];
  const priorities = ["none", "high", "medium", "low", "urgent"];
  const plain = Array.from({ length: 24 }, (_, n) => ({
    title: `Issue number ${n + 1}`,
    status: statuses[n % 6],
    priority: priorities[n % 5],
  }));
  await ann.issues(...plain, {
    title: "Remember the last searches of a person on every device that this person uses",
    status: "Todo",
    assignee: "ann",
    labels: ["customer request"],
  });
  const key = await agent.issue("Search waits for the index to be rebuilt after each write of an issue", {
    status: "In Progress",
    priority: "high",
    assignee: "ann",
    project,
    labels: ["bug", "search"],
    description: text,
  });
  await ann.comment(key, "The rebuild takes 1.8 of the 1.9 seconds.");
  await agent.comment(key, "I moved it out of the transaction. Which limit do you want, @ann?");
  await agent.issue("Rename the search index columns", { status: "In Review", priority: "low" });
  return key;
}

function camera(page: Page, name: string) {
  let shots = 0;
  return async (what: string) => {
    // A dialog and a toast come in with a transition.
    await page.evaluate(() => Promise.allSettled(document.getAnimations().map((animation) => animation.finished)));
    await page.screenshot({ path: `${process.env.LOOK_DIR}/${name}-${String(++shots).padStart(2, "0")}-${what}.png` });
  };
}

async function press(page: Page, ...keys: string[]) {
  for (const key of keys) await page.keyboard.press(key);
}

for (const colorScheme of ["light", "dark"] as const) {
  test.describe(colorScheme, () => {
    test.use({ colorScheme });

    test("lists", async ({ page, workspace }) => {
      await fill(workspace);
      const shot = camera(page, `${colorScheme}-lists`);
      await page.goto("inbox");
      await page.locator(".inbox li").first().waitFor();
      await shot("inbox");
      await open(page);
      await press(page, "j", "j");
      await shot("list");
      await press(page, "a");
      await shot("assignee-picker");
      await press(page, "Escape", "Control+k");
      await shot("palette");
      await page.keyboard.type("create an issue");
      await shot("palette-found");
      await press(page, "Escape", "x", "j", "x");
      await shot("selected");
      await press(page, "Escape", "Control+Backspace");
      await shot("undo");
      await page.getByRole("button", { name: "Display" }).click();
      await shot("display");
      await page.goto("issues?layout=board&filter=");
      await page.locator(".card").first().waitFor();
      await press(page, "j");
      await shot("board");
    });

    test("an issue", async ({ page, workspace }) => {
      const key = await fill(workspace);
      const shot = camera(page, `${colorScheme}-issue`);
      await openIssue(page, key);
      await page.locator(".comment").nth(1).waitFor();
      await shot("reading");
      await field(page, "due-date").click();
      await shot("due-date-picker");
      await press(page, "Escape");
      await page.locator(".live-text p").first().click();
      await shot("writing");
      await press(page, "Escape", "m");
      await page.keyboard.type("A comment with `code`.");
      await shot("comment");
      await press(page, "Escape", "c");
      await page.keyboard.type("A new issue");
      await shot("create");
    });

    test("projects and settings", async ({ page, workspace }) => {
      await fill(workspace);
      const shot = camera(page, `${colorScheme}-pages`);
      await page.goto("projects");
      await page.locator(".item a", { hasText: project }).waitFor();
      await shot("projects");
      await page.locator(".item a", { hasText: project }).click();
      await page.getByRole("region", { name: "Milestones" }).waitFor();
      await shot("project");
      for (const tab of ["", "/people", "/tokens", "/integrations"]) {
        await page.goto(`settings${tab}`);
        await page.locator(".settings h2").first().waitFor();
        await shot(`settings${tab.replace("/", "-")}`);
      }
      await page.getByRole("button", { name: "Preferences" }).click();
      await shot("settings-preferences");
      await page.getByRole("button", { name: "E2E" }).click();
      await shot("workspace-menu");
    });
  });
}

test.describe("phone", () => {
  test.use({ viewport: { width: 375, height: 700 } });

  test("every screen", async ({ page, workspace }) => {
    const key = await fill(workspace);
    const shot = camera(page, "phone");
    await open(page);
    await shot("list");
    await page.getByRole("button", { name: "Menu" }).click();
    await shot("sidebar");
    await page.goto("inbox");
    await page.locator(".inbox li").first().waitFor();
    await shot("inbox");
    await openIssue(page, key);
    await page.locator(".comment").nth(1).waitFor();
    await shot("issue");
    await page.locator(".trail").scrollIntoViewIfNeeded();
    await shot("issue-activity");
    for (const path of ["settings", "settings/people"]) {
      await page.goto(path);
      await page.locator(".settings h2").first().waitFor();
      await shot(path.replace("/", "-"));
    }
  });
});

test("the sign-in page", async ({ workspace }) => {
  const page = await workspace.visitor();
  await page.goto("/");
  await page.getByLabel("Email address").waitFor();
  await camera(page, "sign-in")("page");
});
