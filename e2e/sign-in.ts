import { randomInt } from "node:crypto";
import { readFile } from "node:fs/promises";
import { type BrowserContext, type Page, expect } from "@playwright/test";

/** Mail bodies logged for `to` (oldest first) from ../target/e2e/server.log. */
export async function mails(to: string): Promise<string[]> {
  const log = await readFile("../target/e2e/server.log", "utf8");
  // The server can be in the middle of its last line.
  const lines = log.slice(0, log.lastIndexOf("\n") + 1).split("\n");
  const written = lines.filter((line) => line.startsWith("{") && line.includes('"subject"'));
  const all = written.map((line) => JSON.parse(line).fields);
  return all.filter((mail) => mail.to === to).map((mail) => mail.text);
}

/** Sign-in codes sent to `to` (excludes unread-inbox digest mails). */
async function codes(to: string) {
  const all = await mails(to);
  return all.filter((mail) => mail.includes("your code to sign in")).map((mail) => mail.slice(0, 8));
}

/** An address of its own for each caller: the server limits the sign-ins from one address. */
export const caller = () => ({ "X-Real-IP": `10.${randomInt(256)}.${randomInt(256)}.${randomInt(256)}` });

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
