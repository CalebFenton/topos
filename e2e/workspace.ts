import { execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { promisify } from "node:util";
import {
  type APIRequestContext,
  type Browser,
  type BrowserContext,
  type Page,
  expect,
  test as base,
} from "@playwright/test";
import { caller, signedIn } from "./sign-in.ts";

const run = promisify(execFile);

/** Fields of a request, or an answer as JSON. */
// oxlint-disable-next-line typescript/no-explicit-any -- the schema test of the server owns the shapes
type Json = any;

/** The HTTP API, as the holder of one token uses it. */
export class Client {
  readonly token: string;
  private readonly request: APIRequestContext;

  constructor(request: APIRequestContext, token: string) {
    this.request = request;
    this.token = token;
  }

  private async send(method: string, path: string, data?: Json, headers = {}): Promise<Json> {
    const answer = await this.request.fetch(`/api/v1/${path}`, {
      method,
      data,
      headers: { Authorization: `Bearer ${this.token}`, ...headers },
    });
    const body = await answer.text();
    expect(answer.ok(), `${method} ${path}: ${body}`).toBe(true);
    return body && JSON.parse(body);
  }

  get = (path: string) => this.send("GET", path);
  post = (path: string, data?: Json) => this.send("POST", path, data);
  put = (path: string, data?: Json) => this.send("PUT", path, data);
  patch = (path: string, data: Json) => this.send("PATCH", path, data);
  delete = (path: string) => this.send("DELETE", path);

  /** Makes an issue and returns its key. */
  async issue(title: string, fields: Json = {}): Promise<string> {
    return (await this.post("issues", { team: "ENG", title, ...fields })).key;
  }

  /** Makes issues in one step, the first one first, and returns their keys. */
  async issues(...all: { title: string; [field: string]: Json }[]): Promise<string[]> {
    const issues = all.map((issue) => ({ team: "ENG", ...issue }));
    const made = await this.post("issues/batch", { issues });
    return made.items.map((issue: { key: string }) => issue.key);
  }

  read = (key: string) => this.get(`issues/${key}`);
  edit = (key: string, patch: Json) => this.patch(`issues/${key}`, patch);
  comment = (key: string, body: string) => this.post(`issues/${key}/comments`, { body });

  /** Titles of the issues that `filter` finds, oldest first. */
  async titles(filter: string): Promise<string[]> {
    const found = await this.get(`issues?sort=created&filter=${encodeURIComponent(filter)}`);
    return found.items.map((issue: { title: string }) => issue.title);
  }

  /** Uploads a file and returns the Markdown that shows it. */
  async file(name: string, bytes: string | Buffer): Promise<string> {
    const type = { "Content-Type": "application/octet-stream" };
    return (await this.send("POST", `files?name=${name}`, Buffer.from(bytes), type)).markdown;
  }
}

/** A workspace that one test has for itself, with the team Engineering (ENG) and nothing else. */
export class Workspace {
  readonly slug = `e2e-${randomBytes(5).toString("hex")}`;
  /** Of Ann Okafor, its admin. */
  readonly email = this.address("ann");
  ann!: Client;
  /** An agent with a token of Ann. */
  agent!: Client;

  private readonly browser: Browser;
  private readonly request: APIRequestContext;
  private readonly contexts: BrowserContext[] = [];

  constructor(browser: Browser, request: APIRequestContext) {
    this.browser = browser;
    this.request = request;
  }

  /** An address that no other test has: all tests share one mail log. */
  address(name: string) {
    return `${name}@${this.slug}.example.com`;
  }

  async create() {
    const server = async (...words: string[]) => (await run(process.env.TOPOS_SERVER!, words)).stdout.trim();
    const { slug, email } = this;
    const ann = ["--email", email, "--username", "ann", "--person", "Ann Okafor"];
    const token = await server("create-workspace", "--slug", slug, "--name", "E2E", ...ann);
    this.ann = new Client(this.request, token);
    const agent = ["--user", "ann", "--name", "claude-code"];
    this.agent = new Client(this.request, await server("create-token", "--workspace", slug, ...agent));
    await this.ann.post("teams", { key: "ENG", name: "Engineering" });
  }

  /** Runs `toposctl` as the agent. */
  async cli(...words: string[]) {
    const env = { ...process.env, TOPOS_TOKEN: this.agent.token };
    return (await run(process.env.TOPOS_CLI!, words, { env })).stdout.trim();
  }

  /** A browser of its own, where nobody is signed in. */
  async visitor(): Promise<Page> {
    const baseURL = `${process.env.TOPOS_URL}/${this.slug}/`;
    const context = await this.browser.newContext({ baseURL, extraHTTPHeaders: caller() });
    this.contexts.push(context);
    return context.newPage();
  }

  /** A second person, who has joined and signed in in a browser of their own. */
  async join(username: string, name: string): Promise<Page> {
    const email = this.address(username);
    await this.ann.post("invitations", { emails: [email], role: "member" });
    const page = await this.visitor();
    await signedIn(page.context(), email);
    const answer = await page.request.post("/api/v1/account/memberships", {
      data: { workspaceSlug: this.slug, name, username },
      headers: { "Sec-Fetch-Site": "same-origin" },
    });
    expect(answer.ok(), await answer.text()).toBe(true);
    return page;
  }

  async close() {
    await Promise.all(this.contexts.map((context) => context.close()));
  }
}

type Fixtures = { noPageErrors: void; workspace: Workspace };

/**
 * Each test has a workspace, where Ann is signed in. Addresses without a slash in front are of
 * that workspace.
 */
export const test = base.extend<Fixtures>({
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
  workspace: async ({ browser, playwright }, use) => {
    const request = await playwright.request.newContext({ baseURL: process.env.TOPOS_URL });
    const workspace = new Workspace(browser, request);
    await workspace.create();
    await use(workspace);
    await workspace.close();
    await request.dispose();
  },
  baseURL: async ({ workspace }, use) => use(`${process.env.TOPOS_URL}/${workspace.slug}/`),
  context: async ({ context, workspace }, use) => {
    await signedIn(context, workspace.email);
    await use(context);
  },
});
