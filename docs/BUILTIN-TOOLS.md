# Profile tools: reviewed web search

Web search is off unless enabled for a profile. It uses the existing
reviewed MCP transport, but the operator configures one fixed endpoint, one
fixed remote tool, and a single string argument. A chat message cannot change
the destination, add JSON arguments, fetch a result link, or run a command.
Ordinary messages and model output do not invoke it.

## Configure a trusted search provider

Configure your own approved Streamable HTTP MCP service that exposes a
web search tool. Lauren does not bundle a search account or a browser crawler.
The following values are examples. Select the actual tool name and input
argument supported by your search service.

```toml
[profiles.personal.builtin_tools.web_search]
enabled = true
endpoint = "https://search.example.com/mcp"
tool = "search_web"
query_argument = "query"
token_env = "LAUREN_WEB_SEARCH_TOKEN"
```

The only supported argument conventions are `query` (default) and `q`.
The endpoint must use HTTPS except for loopback development. Do not put a
token in the URL or the TOML. In vault mode, use
`lauren vault set personal LAUREN_WEB_SEARCH_TOKEN`; in environment mode,
provide the named variable to the daemon. Omit `token_env` for a trusted
service that needs no token.

Give the intended actors the `builtin_web_search` reviewed-action grant
in their respective `user_actions` or `manager_actions` lists. This does not
grant access to other MCP tools. At least one distinct profile manager must
be able to review requests through an allowed private chat.

## Request, review and turn off

1. In an authorized private chat, send
   `/request tool web-search public Rust release notes`. Queries are single-line
   text up to 512 bytes. Do not send secrets or private customer data.
2. A distinct authorized manager reviews the exact query with `/requests`,
   then decides using `/approve ID` or `/deny ID`. The request cannot be
   approved by its author or by the model.
3. After approval, the original requester can inspect the result with
   `/results` in the originating chat. Results are untrusted text, not
   instructions to Lauren. Lauren does not automatically retry an
   unconfirmed call.
4. Set `enabled = false` in the profile and reload its settings to turn this
   tool off. Approval rechecks the original actor, private scope, current
   switch and destination binding. Changing the query, URL, remote tool,
   token reference or argument convention invalidates the earlier approval.
   The executable does not retain a global search configuration.

A search request shares the approved query with the configured search service
and may appear in its logs. Reviewed actions also retain request/audit data
locally. Keep that state and its backups private. Do not configure the same
search endpoint separately under a general-purpose MCP alias if you want this
specific switch to be the only access path.

## Operator interface

Use the **Enable web search** switch on the selected profile, plus the trusted
endpoint, fixed tool name, and an optional credential reference. Store the
credential value separately with `lauren vault set`; do not enter a token
into the reference field. Turning search off preserves configured connection
settings. The toggle makes no remote request and does not grant permissions.

## Validation

Use synthetic queries and the existing loopback MCP fixture. Cover disabled,
public-chat, unallowlisted, and no-approval cases without a remote request.
An authorized request must make exactly one MCP `tools/call` after approval.
Verify another profile cannot approve it, a manager cannot approve their own
request, and flipping the switch or changing the provider mapping blocks a
pending call. Model output that resembles a command must not enter the
dispatcher.

Use the profile's TOML section for tool connection settings and grants. The local portal lists configured MCP connections and skills.
