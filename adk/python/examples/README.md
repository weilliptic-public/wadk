# Examples

Install the Weil SDK in your Python environment before running the examples.

Examples are grouped by the SDK surface they demonstrate:

- `audit/`: direct audit logging and HTTP audit streaming examples.
- `auth/`: signature verification helpers and standalone auth examples.
- `langchain/`: LangChain agent integrations.
- `mcp/`: MCP servers and clients; `secured_audit_starter.py` shows audited
  tools, admin-only access, and combined permission rules.
- `tracer/`: trace and graph-trace examples.
- `wallet/`: wallet, derived-account, and secure-wallet examples.
- `google-adk/`, `adk-ported/`, `strands/`: framework-specific agent examples.
- `multi-framework/`: examples that combine more than one agent framework.
- `agents_fleet/`, `customer_support_triage/`: larger end-to-end sample apps.

For `agents_fleet/`, add at least two identities to `fleet_config.py` and set
`OPENAI_API_KEY` and their matching `WEIL_AGENT_SECRET_KEY_1`,
`WEIL_AGENT_SECRET_KEY_2`, and so on in `agents_fleet/.env`. Set
`SENTINEL_HOST` there if you use a different Sentinel. Start the server, then
run the client in another terminal from the Python SDK directory:

```bash
python examples/agents_fleet/mcp_server.py
python examples/agents_fleet/test_random_agent.py
```

Run the ADK documentation jobs as modules from `adk-ported/adk_team/`.

```bash
python -m adk_documentation.adk_docs_updater.main
python -m adk_documentation.adk_release_analyzer.main
```

## Agent identity signing

Identity examples use `auth_signer` with the authentication key registered for
the identity. The signer returns a compact secp256k1 signature over the SHA-256
hash of the message. See the [multi-agent MCP example](mcp/multi_agent_identity.py)
for an implementation.
