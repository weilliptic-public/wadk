# Local and remote agent trace

The planner calls a local pricing agent and a fulfillment agent over secured
A2A. Each has its own identity. The fulfillment server runs on localhost in
the same process; the A2A call still uses HTTP and signed requests.

Set `ANTHROPIC_API_KEY` and `WEIL_SENTINEL_HOST`, then configure an Agent
Registry identity and its authentication secret for each agent:

```sh
export WEIL_IDENTITY_TRACE_PLANNER=...
export WEIL_SECRET_KEY_TRACE_PLANNER=...
export WEIL_IDENTITY_TRACE_PRICING=...
export WEIL_SECRET_KEY_TRACE_PRICING=...
export WEIL_IDENTITY_TRACE_FULFILLMENT=...
export WEIL_SECRET_KEY_TRACE_FULFILLMENT=...
```

The example signs each identity's challenges with its agent's auth key.
The SDK never reads the key: in your own code, pass a `client.AuthSigner` that
signs wherever the key lives (KMS, Vault, ...) to `weiladk.FromIdentity`.

The identities need access to the tracer and WeilStream applets. Alternatively,
set `WEIL_WALLET_TRACE_PLANNER`, `WEIL_WALLET_TRACE_PRICING`, and
`WEIL_WALLET_TRACE_FULFILLMENT` to wallet files; without either setting the
example creates local wallets.
The planner's wallet must be linked to an organization; automatically created
local wallets have no organization and cannot publish the trace by default.

From `weil_adk`, run:

```sh
go run ./examples/multi_agent_trace
```

The example publishes to the existing `audits` topic on the planner's
`publisher::<org>` applet. The `audits` topic must already exist on that publisher.
