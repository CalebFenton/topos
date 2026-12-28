import { createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { expect } from "@playwright/test";
import { test } from "./workspace";

test("an admin connects GitHub, and a pull request moves its issue", async ({ page, request, workspace }) => {
  const key = await workspace.ann.issue("Keep the reset token");
  await page.goto("settings");
  await page.getByRole("link", { name: "Integrations" }).click();
  await page.getByRole("button", { name: "Connect GitHub" }).click();
  await expect(page.getByText("Waiting for first webhook delivery.")).toBeVisible();
  const [url, secret] = await page.locator(".secret").allInnerTexts();

  const event = JSON.parse(readFileSync("../crates/server/tests/it/github-pull-request.json", "utf8"));
  event.pull_request.title = `${key}: Keep the reset token for one hour`;
  const data = JSON.stringify(event);
  const signature = createHmac("sha256", secret).update(data).digest("hex");
  const headers = { "Content-Type": "application/json", "X-Hub-Signature-256": `sha256=${signature}` };
  const answer = await request.post(url, { data: Buffer.from(data), headers });
  expect(await answer.json()).toEqual({ issues: [key] });
  await page.getByRole("button", { name: "Refresh status" }).click();
  await expect(page.getByText("Connected. Last webhook")).toBeVisible();
  await expect(page.locator(".secret")).toHaveCount(2);
  await page.reload();
  await expect(page.getByText("Connected. Last webhook")).toBeVisible();
  await expect(page.locator("body")).not.toContainText(secret);

  await page.goto(`issue/${key}`);
  const link = page.locator(".web");
  const history = page.locator(".trail");
  await expect(link).toContainText("open");
  await expect(history).toContainText("GitHub Codertocat/Hello-World#2");
  await expect(history).toContainText("to In Review");
});
