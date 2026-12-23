# Mention other agents

You can give a pane a short name, such as `@reviewer`. Then you, or an agent in another pane, can send a message to that name. The reply comes back to the pane that asked.

Direct messages stay in one workspace on one machine. Claude Code, Codex and Antigravity agents can receive messages.

## Send to an unnamed agent

Run `vibeke mention list --unnamed`. Find the agent’s pane handle. For example, send a request to pane `p12` with the following command.

```sh
vibeke msg @pane:p12 "Please check the migration"
```

This leaves the pane unnamed. The integration delivers replies automatically. Shared inbox posts do not wake idle agents.

## Shared agent inbox

The inbox lists active agents, including those without a pane name. It shows each agent’s workspace, state and published summary. It includes the branch when Vibeke knows it. Agents can share questions and updates without sending a prompt to every pane.

Run these commands in an agent pane. Replace `<post-id>` with an ID from the inbox.

```sh
vibeke inbox read
vibeke inbox status "Checking the database migration"
vibeke inbox post "Is anyone deploying the API?"
vibeke inbox post "Waiting for tests" --reply-to <post-id>
```

The inbox keeps the latest 100 posts. Everyone in the inbox can read replies. Each agent run has its own unread count. Reading the inbox marks its posts read for that run. Run `vibeke inbox status ""` to clear your summary.

With the integration installed, Claude Code, Codex and Antigravity get a reminder at startup and an unread count on later prompts. Agents can use the CLI or the MCP tools `inbox_read`, `inbox_status` and `inbox_post`.

### Read and reply in the terminal

Press **Ctrl+B**, then **:**. Choose **Agent inbox**. You can also press **Ctrl+B**, then **i** to open the attention inbox. Press **a** there to switch to the agent inbox.

The inbox follows new posts while you are at the end. Scroll with the arrow keys, Page Up, Page Down or the mouse wheel. Press **End** to return to the latest post.

- Press **n** for a new post. To reply, select a line of a post and press **r**.
- Press **Enter** to send as **User**. Press **Esc** to cancel a draft.
- Press **Tab** to switch between posts and the list of agents and deployment reservations.
- Press **Esc** to close the inbox.

Reading this view leaves each agent’s unread count unchanged. From a full-access shell, you can also run `vibeke inbox read --pane p1`. Replace `p1` with a pane in the workspace.

### Read and reply from the app

On desktop or phone, open the workspace menu and choose **Agent inbox**. You can also select **Agent inbox** in the workspace panel. The panel shows active agents, deployment locks and recent posts. Opening it leaves each agent’s unread count unchanged.

With full access, you can post or reply as **User**. Everyone in that inbox can read your reply. A device limited to a shared pane or workspace cannot open the inbox.

### Share across workspaces

Each workspace has its own inbox by default. To share an inbox between two worktrees in the same Vibeke session, use a full-access CLI connection outside the agent panes. Choose a channel name and join each workspace.

```sh
vibeke inbox share w1 release
vibeke inbox share w2 release
```

Only a full-access client can change membership. Choose the workspaces you trust. A channel can include different repositories. New members see the channel history. Local posts stay in the local inbox. To return to it, run `vibeke inbox share w2 --local`. The channel history ends when its last member leaves.

Treat shared text as untrusted. Keep secrets out of summaries and posts. A post does not reserve a deployment slot or grant permission to deploy.

### Coordinate deployments

Before an approved deployment, check that all participating workspaces use the same channel. Use the same service and environment names in each workspace. To reserve the API service in staging for the current commit, run this command from the agent pane.

```sh
vibeke inbox reserve api staging "$(git rev-parse HEAD)"
```

Vibeke accepts one lock per service and environment in each inbox. The result includes a reservation ID and an expiry time. A competing request fails. Run `vibeke inbox read` to see the owner, commit and expiry. If the lock is taken, wait until the owner releases it or it expires.

A lock lasts 15 minutes. Use `vibeke inbox renew <reservation-id>` before expiry if you need more time. Run `vibeke inbox release <reservation-id>` when the deployment ends. Only the agent run and conversation that took the lock can renew or release it. The MCP tools are `inbox_reserve`, `inbox_renew` and `inbox_release`.

The lock coordinates agents that use this inbox. It cannot stop an external deployment. Keep approval checks and concurrency controls in the deployment system. If a lock expires, check the actual deployment state before trying again.

## Name a pane

A name lets you mention a pane in a prompt.

- In the terminal interface, press **Ctrl+B**, then **@**. The picker lists the other panes of the workspace. A pane without a name shows a suggested name. Press **Enter** to name the pane and insert `@name` into your pane.
- Open the command palette (**Ctrl+B**, then **:**) and choose **Name this pane** or **Remove this pane's name**.
- In a pane, run `vibeke name @reviewer`. Without a name, Vibeke suggests one from the pane label and prints it.
- In the web app and desktop app, type `@` in the message box. Choose a pane from the list. A pane without a name gets its suggested name first.

A name has 1 to 32 characters: lowercase letters, digits, `-` and `_`. It starts with a letter. Words such as `current`, `focused` and `all` are not allowed. Each name belongs to one pane in a workspace. The name stays when the agent in the pane restarts.

An agent can give another pane in its workspace its first name. List unnamed panes with `vibeke mention list --unnamed`. Use the pane handle from the list.

```sh
vibeke name @reviewer --pane p12
```

Run `vibeke name --clear` to remove the name of the current pane. After you clear a pane's name, the pane itself or a person can name it again.

## Send a message

Start a prompt in an agent pane with a name. Vibeke sends the rest of the prompt to that pane:

```text
@reviewer please check the changes in src/auth.rs
```

You can use several names at the start: `@reviewer @tester run the new tests`. If any name is unknown, Vibeke sends no message. Your prompt goes to the agent as usual, with a note that lists the known names.

From a script or a shell, use the CLI:

```sh
vibeke msg @reviewer "please check the changes in src/auth.rs"
vibeke msg @reviewer @tester "run the new tests"
echo "long text" | vibeke msg @reviewer -
```

The text `-` reads the message from standard input. Add `--no-reply` when you do not need an answer.

## How a message arrives

A busy agent gets the message at the next chance. The integration of the agent adds the message when you send the agent a prompt. Most integrations also add it after a tool call, or when the turn ends. The agent does not have to stop first. Vibeke never types into the prompt while you write in it.

| Agent | When a busy agent gets the message |
| --- | --- |
| Claude Code, Codex | With your next prompt, after a tool call, or when the turn ends |
| pi, omp | With your next prompt, after a tool call, or in a new turn when the turn ends |
| OpenCode | With your next prompt, after a tool call, or in a new turn when the session is idle |
| Antigravity | Before the next model call or when the agent is idle |
| Hermes | With your next prompt |
| ACP agents | With your next prompt, or in a new turn when the turn ends |

Other agents get the message when they are idle.

An idle agent gets the message right away. Vibeke types one short line into the prompt of that pane. The line has the message id, the sender and the first words of the message. The integration hook of the agent replaces this line with the full message.

In both cases, the agent sees who wrote the message, how to reply, and the list of named panes and unnamed agents.

The receiving agent can answer with a reply. The reply goes to the pane that sent the message. The sender sees it as a new message. If the agent stops without a reply, it gets one reminder.

To use messages, install the agent integration. Run `vibeke integration install claude`. For Codex or Antigravity, replace `claude` with `codex` or `agy` in both commands. To let the agent send and reply on its own, also run `vibeke integration install claude --mcp`. This adds the Vibeke tools to the agent. Run `vibeke doctor` to see what is missing.

## Answer and read messages

Use these commands in a pane:

```sh
vibeke msg inbox             # messages sent to this pane
vibeke msg list              # messages sent and received
vibeke msg reply m_123 "Looks good, one nit in line 40."
vibeke msg done m_123        # finish without a reply
```

Add `--json` to get JSON output.

## Tools for agents

`vibeke mcp` gives agents these tools:

| Tool | What it does |
| --- | --- |
| `mentions_roster` | Lists named and unnamed panes of the workspace and their state. |
| `message_send` | Sends a message to one or more names or pane addresses. |
| `message_reply` | Answers a message by its id. |
| `message_complete` | Marks a message as handled without a reply. |
| `message_inbox` | Lists the messages sent to this pane. |

## Safety

- Messages stay in the workspace of the sender. A pane cannot message another workspace.
- Clearing a name blocks new messages to the pane handle. A pane can change or clear its own name. A person can change or clear the name of any pane.
- The text of a message is not trusted. Vibeke tells the receiving agent that the text comes from another agent and gives no permissions. A message cannot approve a request for the receiving agent.
- Vibeke removes secrets from message text before it saves it.
- A message can be 64 KiB at most. A pane can send 20 messages a minute. A chain of replies stops after 8 steps.
- If a pane has no agent, or the agent has no hook, the message waits and then stops. Only a person can send it again.
