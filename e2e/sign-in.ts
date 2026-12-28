import { readFile } from "node:fs/promises";
import { type BrowserContext, type Page, expect, test as base } from "@playwright/test";

/** Mail bodies logged for `to` (oldest first) from ../target/e2e/server.log. */
export async function mails(to: string): Promise<string[]> {
  const lines = (await readFile("../target/e2e/server.log", "utf8")).split("\n");
  const written = lines.filter((line) => line.startsWith("{") && line.includes('"subject"'));
  const all = written.map((line) => JSON.parse(line).fields);
  return all.filter((mail) => mail.to === to).map((mail) => mail.text);
}

/** Sign-in codes sent to `to` (excludes unread-inbox digest mails). */
async function codes(to: string) {
  const all = await mails(to);
  return all.filter((mail) => mail.includes("your code to sign in")).map((mail) => mail.slice(0, 8));
}

/** Unique X-Real-IP per caller to avoid tripping the per-IP sign-in rate limit. */
let callers = 0;
export const caller = () => ({ "X-Real-IP": `192.0.2.${++callers}` });

export async function signIn(page: Page, email: string) {
  const before = (await codes(email)).length;
  await page.getByLabel("Email address").fill(email);
  await page.getByRole("button", { name: "Send sign-in code" }).click();
  await expect(page.getByLabel("Code")).toBeFocused();
  await expect.poll(async () => (await codes(email)).length).toBe(before + 1);
  // The eighth digit signs in.
  await page.getByLabel("Code").fill((await codes(email))[before]);
}

export async function signedIn(context: BrowserContext, email: string) {
  const headers = caller();
  const before = (await codes(email)).length;
  const asked = await context.request.post("/api/v1/sign-in-codes", { data: { email }, headers });
  const { id } = await asked.json();
  await expect.poll(async () => (await codes(email)).length).toBe(before + 1);
  const code = (await codes(email))[before];
  const answer = await context.request.post("/api/v1/sessions", { data: { id, code }, headers });
  expect(answer.status()).toBe(200);
}

/** Signed in as Ann with a fresh session per test to stay under per-session rate limits. */
export const test = base.extend<{ noPageErrors: void }>({
  /**
   * Fails a test when any page of any context throws what nothing catches, such as a panic of the
   * WebAssembly. It closes the page, so that the test ends there and not after a timeout.
   */
  noPageErrors: [
    async ({ browser }, use) => {
      const errors: Error[] = [];
      const watch = (context: BrowserContext) => {
        context.on("weberror", (thrown) => {
          errors.push(thrown.error());
          void thrown.page()?.close();
        });
      };
      browser.on("context", watch);
      await use();
      browser.off("context", watch);
      expect(errors, "errors that no code of the page caught").toEqual([]);
    },
    { auto: true },
  ],
  context: async ({ context }, use) => {
    await signedIn(context, "ann@example.com");
    await use(context);
  },
});
