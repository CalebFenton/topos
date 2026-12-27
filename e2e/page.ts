import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { type Page, expect } from "@playwright/test";

export const token = process.env.TOPOS_TOKEN;

export async function open(page: Page, path = "/e2e/issues") {
  await page.goto(`${path}`);
  await expect(page.locator(".issue").first()).toBeVisible();
}

export const active = "/e2e/issues?filter=category:started,unstarted";

export const current = (page: Page) => page.locator(".issue.current");
export const keyOf = (page: Page) => current(page).locator(".key").innerText();
export const row = (page: Page, key: string) => page.locator(".issue", { has: page.getByText(key, { exact: true }) });

export async function moveTo(page: Page, place: number) {
  await page.keyboard.press("Home");
  for (let step = 1; step < place; step++) await page.keyboard.press("j");
  return keyOf(page);
}

export async function pick(page: Page, key: string, words: string) {
  await page.keyboard.press(key);
  await page.keyboard.type(words);
  await page.keyboard.press("Enter");
}

export async function change(key: string, patch: Record<string, string>) {
  const fields = Object.entries(patch).flatMap(([field, value]) => [`--${field}`, value]);
  await topos("issue", "edit", key, ...fields);
}

export async function topos(...words: string[]) {
  const { stdout } = await promisify(execFile)(process.env.TOPOS_CLI!, words);
  return stdout.trim();
}

/** Runs `toposctl` as Ann's agent. */
export async function agent(...words: string[]) {
  const env = { ...process.env, TOPOS_TOKEN: process.env.TOPOS_AGENT_TOKEN };
  const { stdout } = await promisify(execFile)(process.env.TOPOS_CLI!, words, { env });
  return stdout.trim();
}

export const status = (page: Page, key: string) => row(page, key).locator("button").nth(1);
export const priority = (page: Page, key: string) => row(page, key).locator("button").nth(0);
export const assignee = (page: Page, key: string) => row(page, key).locator(".assignee");
