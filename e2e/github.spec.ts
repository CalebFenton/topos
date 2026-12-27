import { createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { expect } from "@playwright/test";
import { topos } from "./page";
import { test } from "./sign-in";

test("an admin connects GitHub, and a pull request moves its issue on the open page", async ({ page, request }) => {
  const issue = await topos("issue", "create", "Keep the reset token", "--team", "ENG");
  const key = issue.match(/ENG-\d+/)![0];
  await page.goto("/e2e/settings");
  await page.getByRole("link", { name: "Integrations" }).click();
  await page.getByRole("button", { name: "Connect GitHub" }).click();
  await expect(page.getByText("Waiting for first webhook delivery.")).toBeVisible();
  const [url, secret] = await page.locator(".secret").allInnerTexts();

  const event = JSON.parse(readFileSync("../crates/server/tests/it/github-pull-request.json", "utf8"));
  const pull = event.pull_request;
  pull.title = `${key}: Keep the reset token for one hour`;
  const tell = async () => {
    const data = JSON.stringify(event);
    const signature = createHmac("sha256", secret).update(data).digest("hex");
    const headers = {
      "Content-Type": "application/json",
      "X-Hub-Signature-256": `sha256=${signature}`,
    };
    const answer = await request.post(url, { data: Buffer.from(data), headers });
    expect(await answer.json()).toEqual({ issues: [key] });
  };
  await tell();
  await page.getByRole("button", { name: "Refresh status" }).click();
  await expect(page.getByText("Connected. Last webhook")).toBeVisible();
  await expect(page.locator(".secret")).toHaveCount(2);
  await page.reload();
  await expect(page.getByText("Connected. Last webhook")).toBeVisible();
  await expect(page.locator("body")).not.toContainText(secret);

  await page.goto(`/e2e/issue/${key}`);
  const link = page.locator(".web");
  const history = page.locator(".trail");
  await expect(link).toContainText("open");
  await expect(history).toContainText("GitHub Codertocat/Hello-World#2");
  await expect(history).toContainText("to In Review");
  Object.assign(pull, { state: "closed", merged: true });
  pull.merged_at = pull.updated_at = "2026-12-22T12:00:00Z";
  await tell();
  await expect(link).toContainText("merged");
  await expect(history).toContainText("pull request merged");
  await expect(history).toContainText("changed status from In Review to Done");
});
