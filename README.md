<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/header-dark.svg">
    <img alt="Topos" src="docs/assets/header-light.svg" width="260" height="64">
  </picture>
</h1>

Topos is an issue tracker for software projects where coding agents do most of the filing. Agents search for, create, claim, comment on, and close issues through the `toposctl` command line or its Model Context Protocol (MCP) server. You supervise the same workspace from a fast web app that is built for the keyboard.

Other trackers can make this way of working slow or expensive. Many of their APIs follow the forms of a web page, so an agent spends calls and tokens on ID lookups and large responses before it changes one field. Semantic search, duplicate detection, and audit logs are often part of per-seat business plans, and some trackers have no self-hosted version. Topos puts these capabilities in one server that you run yourself, beside a PostgreSQL database. It was built for personal projects, and anyone is free to use and self-host it.

## How Topos works

Browsers and coding agents use the same server, and an issue edit follows the same rules whoever makes it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg">
  <img alt="Browsers and coding agents use one Topos server, which stores issues in PostgreSQL." src="docs/assets/architecture-light.svg" width="604" height="196">
</picture>

### Agents get short commands and safe writes

An agent names things the way a person does. Issue keys, status names, usernames, and URLs work wherever an ID works, so an agent can write without a lookup first. When a name is wrong, the error lists the names that exist, and the agent can correct the command on its next call. Output is compact text by default. JSON is available for every command, and a failed command then returns its error as JSON too.

Several agents often work on one project at the same time, so Topos makes their races safe. When two agents claim the same issue, one of them gets it. The other gets a conflict error that names who has the issue and since when. An update can also state the values that the agent last read, and the server refuses the update if those values have changed. If an agent repeats the same create command after a lost connection, Topos returns the first issue and makes no duplicate. A dry run executes the real write in the database, reports the result, and rolls it back.

### The browser holds the workspace

The web app keeps a live copy of the workspace's issues in memory, and the server streams every change to it. Lists, filters, and navigation read that copy, so they respond without a network request. An edit appears immediately, travels to the server in the background, and can be undone.

You can do the daily work without a mouse. `Control+K` or `Command+K` opens a command bar that accepts typos and alternative names for a command. Single keys change the status, priority, or assignee of an issue. You edit a title or a Markdown description in place: click the text and type. Topos saves a description each time you pause, so there is no **Save** button.

### Every agent edit is on record

Agents can edit, close, and delete issues as other members do. An agent that must ask before each change gives the work back to you, so Topos depends on a complete history in place of approval steps. Each change records the member, whether an agent made it, the client, and the time. Topos keeps the earlier versions of descriptions and comments. It combines the saves from one session of your typing into one version, and it keeps every agent write as a separate version.

Deleted issues, comments, and files stay in the trash for 30 days, and you can restore them from there. When an agent rewrites, closes, or deletes something that you wrote, Topos tells you in your Inbox. Some actions are permanent, such as a merge of two issues or the deletion of a project, and `toposctl` refuses those without an explicit confirmation. An agent token cannot manage people, tokens, or workspace settings.

### Search by meaning stays on your server

Topos finds issues by their words and by their meaning. A search for "cannot sign in after a reset" can find an issue about an expired password link, even when the two texts share no words. An agent can therefore compare a draft with the existing issues before it files a duplicate.

The embedding model runs on the CPU inside the Topos server. PostgreSQL supplies full-text search and, through `pgvector`, vector search. Because the model is local, search sends no issue text to an external AI service.

For the write path, the sync design, and the scale that Topos is designed for, see the [architecture document](docs/architecture.md).

## Quick start

The commands in this section are for Linux.

### Run Topos on your machine

Install [mise](https://mise.jdx.dev), Docker with Compose, Rust through [rustup](https://rustup.rs), and a C compiler. Then set up the repository and start the development server:

```sh
git clone https://github.com/CalebFenton/topos.git
cd topos
scripts/setup
mise run dev
```

The first start compiles every dependency, so later starts are much faster. In a second terminal, create a workspace and install `toposctl` in `~/.local/bin`:

```sh
mise run workspace
mise run install
```

The `mise run workspace` command prints an API token. Keep it for the next section. To use the web app, open <http://127.0.0.1:7310> and sign in as `dev@example.com`. The development server sends no mail, so read the sign-in code in the output of `mise run dev`.

### Connect your coding agents

Sign in with the token, and then create a team and its first issue:

```sh
toposctl auth login http://127.0.0.1:7310
toposctl team create ENG Engineering
toposctl issue create --team ENG -t "Password reset link works only once"
toposctl issue claim ENG-1
```

The token from `mise run workspace` has all of your permissions. For a coding agent, open **Settings**, select **Tokens**, and create an **Agent** token. Sign in with that token so that Topos marks its writes as agent activity.

An agent that can run shell commands needs only a skill file, which `toposctl` prints. If your agent reads skills from another directory, change the path:

```sh
mkdir -p ~/.agents/skills/topos
toposctl skill > ~/.agents/skills/topos/SKILL.md
```

For an MCP client, add `toposctl` as a server that uses standard input and output:

```json
{ "mcpServers": { "topos": { "command": "toposctl", "args": ["mcp"] } } }
```

Run `toposctl --help` to see the commands. To call the HTTP API directly, read the [API conventions](docs/api.md).

### Deploy with Docker Compose

The [Compose file](deploy/compose.yaml) runs Topos with PostgreSQL, a Caddy web server, and a daily backup. Set up a clone with `scripts/setup`, and then create the settings file:

```sh
mkdir -p ~/.config/topos
cp deploy/production.env.example ~/.config/topos/production.env
chmod 600 ~/.config/topos/production.env
touch ~/.config/private-patterns
```

In `production.env`, set the public URL, the SMTP server, the data and backup directories, and the two database passwords. The comments in the [example settings](deploy/production.env.example) explain each value. Create the backup directory before you deploy. The build also runs the repository's checks, and the check for private text needs the `private-patterns` file, which can be empty.

Build the image, start the containers, and create your workspace:

```sh
scripts/production deploy
scripts/production operator create-workspace --slug acme --name Acme \
    --email dev@example.com --username dev
```

Replace the example workspace and the email address with your own. The second command prints the first API token. Caddy serves plain HTTP, so put a reverse proxy that handles HTTPS in front of it.

### Import from Linear or Plane

Topos can import your existing issues with their keys, dates, authors, and comments. The export scripts only read from the old tracker, and they report what Topos cannot hold. They need `jq`. Before you import, sign in to `toposctl` with an administrator's **Person** token.

For Linear, sign in to [linctl](https://github.com/dorkitude/linctl), and then export a team and import it:

```sh
scripts/from-linear ~/linear-export ENG
scripts/import-linear ~/linear-export
```

For Plane, sign in to [planectl](https://github.com/CalebFenton/planectl), and then export a project and import it:

```sh
scripts/from-plane ~/plane-export ENG
toposctl import ~/plane-export/topos.jsonl
```

Plane attachments do not move with the issues. The [import reference](docs/api.md#import-and-export) describes what each import keeps, and how to match old email addresses to Topos users.
